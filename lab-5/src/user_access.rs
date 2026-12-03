//! Safe copies between the kernel and the current user address space.
//!
//! User virtual addresses are untrusted. A copy walks the current user page
//! table one page at a time and never dereferences a user virtual address
//! directly: every chunk is sourced from or written to the physical frame
//! backing the translated PTE.

use crate::mm::{PageTable, PteFlags, VirtAddr, PAGE_SIZE};

fn checked_range(address: usize, len: usize) -> Result<usize, &'static str> {
    address.checked_add(len).ok_or("user range overflow")
}

fn translation(
    page_table: &PageTable,
    address: usize,
) -> Result<crate::mm::PageTableEntry, &'static str> {
    page_table
        .translate(VirtAddr(address).floor())
        .ok_or("user page is not mapped")
}

/// Copy `dst.len()` bytes from the user range starting at `user_addr`.
pub fn copy_from_user(
    page_table: &PageTable,
    user_addr: usize,
    dst: &mut [u8],
) -> Result<(), &'static str> {
    checked_range(user_addr, dst.len())?;
    let mut copied = 0usize;
    while copied < dst.len() {
        let address = user_addr + copied;
        let entry = translation(page_table, address)?;
        let flags = entry.flags();
        if !flags.contains(PteFlags::U) || !flags.contains(PteFlags::R) {
            return Err("user page is not readable");
        }
        let offset = address & (PAGE_SIZE - 1);
        let count = (PAGE_SIZE - offset).min(dst.len() - copied);
        let source = (entry.ppn().addr().0 + offset) as *const u8;
        unsafe {
            core::ptr::copy_nonoverlapping(source, dst[copied..].as_mut_ptr(), count);
        }
        copied += count;
    }
    Ok(())
}

/// Copy `src` into the user range starting at `user_addr`.
pub fn copy_to_user(
    page_table: &PageTable,
    user_addr: usize,
    src: &[u8],
) -> Result<(), &'static str> {
    checked_range(user_addr, src.len())?;
    let mut copied = 0usize;
    while copied < src.len() {
        let address = user_addr + copied;
        let entry = translation(page_table, address)?;
        let flags = entry.flags();
        if !flags.contains(PteFlags::U) || !flags.contains(PteFlags::W) {
            return Err("user page is not writable");
        }
        let offset = address & (PAGE_SIZE - 1);
        let count = (PAGE_SIZE - offset).min(src.len() - copied);
        let target = (entry.ppn().addr().0 + offset) as *mut u8;
        unsafe {
            core::ptr::copy_nonoverlapping(src[copied..].as_ptr(), target, count);
        }
        copied += count;
    }
    Ok(())
}

/// Copy a NUL-terminated string into `dst` and return its length without NUL.
pub fn copy_string_from_user(
    page_table: &PageTable,
    user_addr: usize,
    dst: &mut [u8],
) -> Result<usize, &'static str> {
    for index in 0..dst.len() {
        let address = user_addr.checked_add(index).ok_or("string overflow")?;
        let mut byte = [0u8; 1];
        copy_from_user(page_table, address, &mut byte)?;
        dst[index] = byte[0];
        if byte[0] == 0 {
            return Ok(index);
        }
    }
    Err("unterminated user string")
}
