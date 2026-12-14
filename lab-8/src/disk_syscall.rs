//! Lab 7 disk system calls (numbers 14–24) and the Lab 8 file-system test
//! entry point (number 25).
//!
//! The single VirtIO queue is shared by both harts, so every request is
//! serialized by a sleeping lock. The lock is released while a waiter sleeps;
//! it is never a spin lock that would disable interrupts during device I/O.
//! User addresses are always copied through the Lab 5 page-table helpers.

use core::cell::UnsafeCell;

use lab7_disk::buffer::N_BUFFER;
use lab7_disk::file::FileLayer;
use lab7_disk::layout::BLOCK_SIZE;

use crate::process;
use crate::sleep_lock::SleepLock;
use crate::virtio::VirtioBlock;

pub const SYS_ALLOC_BLOCK: usize = 14;
pub const SYS_FREE_BLOCK: usize = 15;
pub const SYS_ALLOC_INODE: usize = 16;
pub const SYS_FREE_INODE: usize = 17;
pub const SYS_SHOW_BITMAP: usize = 18;
pub const SYS_GET_BLOCK: usize = 19;
pub const SYS_READ_BLOCK: usize = 20;
pub const SYS_WRITE_BLOCK: usize = 21;
pub const SYS_PUT_BLOCK: usize = 22;
pub const SYS_SHOW_BUFFER: usize = 23;
pub const SYS_FLUSH_BUFFER: usize = 24;
pub const SYS_LAB8_TEST: usize = 25;

/// The filesystem is installed once by hart 0 before any user process starts.
/// Access is always guarded by `FS_LOCK`; `UnsafeCell` only expresses interior
/// mutability, not concurrent access.
struct FsCell(UnsafeCell<Option<FileLayer<VirtioBlock>>>);

// SAFETY: every access to the inner value happens while `FS_LOCK` is held.
unsafe impl Sync for FsCell {}

static FS: FsCell = FsCell(UnsafeCell::new(None));
static FS_LOCK: SleepLock = SleepLock::new();

/// Publish the boot-time filesystem. Called before the root process is
/// created, so no other hart can race with the initialization.
pub fn install(fs: FileLayer<VirtioBlock>) {
    // SAFETY: single initialization before `INIT_READY` is published.
    unsafe { *FS.0.get() = Some(fs) };
}

/// User-visible buffer handles are one-based; a zero handle is never valid.
fn valid_handle(raw: usize) -> Result<usize, ()> {
    if raw == 0 || raw > N_BUFFER {
        Err(())
    } else {
        Ok(raw - 1)
    }
}

/// Convert a user integer to a block/inode number without silent truncation.
fn resource_number(raw: usize) -> Result<u32, ()> {
    u32::try_from(raw).map_err(|_| ())
}

#[inline(never)]
pub fn dispatch(number: usize, a0: usize, a1: usize) -> isize {
    FS_LOCK.acquire();
    let result = if number == SYS_LAB8_TEST {
        match unsafe { (*FS.0.get()).as_mut() } {
            Some(fs) => {
                crate::lab8_test::run(fs);
                0
            }
            None => -1,
        }
    } else {
        let result = unsafe { (*FS.0.get()).as_mut().ok_or(()) }
            .and_then(|fs| dispatch_inner(fs, number, a0, a1));
        result.map(|value| value as isize).unwrap_or(-1)
    };
    FS_LOCK.release();
    result
}

fn dispatch_inner(
    fs: &mut FileLayer<VirtioBlock>,
    number: usize,
    a0: usize,
    a1: usize,
) -> Result<usize, ()> {
    match number {
        SYS_ALLOC_BLOCK => fs.alloc_block().map(|block| block as usize).map_err(|_| ()),
        SYS_FREE_BLOCK => fs
            .free_block(resource_number(a0)?)
            .map(|_| 0)
            .map_err(|_| ()),
        SYS_ALLOC_INODE => fs.alloc_inode().map(|inode| inode as usize).map_err(|_| ()),
        SYS_FREE_INODE => fs
            .free_inode(resource_number(a0)?)
            .map(|_| 0)
            .map_err(|_| ()),
        SYS_SHOW_BITMAP => match a0 {
            0 | 1 => fs
                .count_allocated(a0 == 0)
                .map(|count| count as usize)
                .map_err(|_| ()),
            _ => Err(()),
        },
        SYS_GET_BLOCK => fs
            .get_block(resource_number(a0)?)
            .map(|handle| handle + 1)
            .map_err(|_| ()),
        SYS_READ_BLOCK => {
            let handle = valid_handle(a0)?;
            let source = fs.block_data(handle).map_err(|_| ())?;
            process::copy_to_user(a1, source).map_err(|_| ())?;
            Ok(0)
        }
        SYS_WRITE_BLOCK => {
            let handle = valid_handle(a0)?;
            // The whole block is copied into kernel memory first, then written
            // through the cache, so a bad user pointer cannot modify the cache.
            let mut data = [0u8; BLOCK_SIZE];
            process::copy_from_user(a1, &mut data).map_err(|_| ())?;
            fs.block_data_mut(handle)
                .map_err(|_| ())?
                .copy_from_slice(&data);
            fs.write_block(handle).map_err(|_| ())?;
            Ok(0)
        }
        SYS_PUT_BLOCK => fs.put_block(valid_handle(a0)?).map(|_| 0).map_err(|_| ()),
        SYS_SHOW_BUFFER => {
            let mut active = [0u32; N_BUFFER];
            let mut inactive = [0u32; N_BUFFER];
            let (active_count, inactive_count) = fs.buffer_orders(&mut active, &mut inactive);
            Ok((active_count << 16) | inactive_count)
        }
        SYS_FLUSH_BUFFER => Ok(fs.flush_buffers(a0)),
        _ => Err(()),
    }
}
