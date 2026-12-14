use super::{DirEntryInfo, File, FileMeta};
use crate::drivers::BLOCK_DEVICE;
use crate::mm::UserBuffer;
use crate::sync::UPIntrFreeCell;
use alloc::sync::Arc;
use alloc::vec::Vec;
use bitflags::*;
use easy_fs::{EasyFileSystem, Inode};
use lazy_static::*;

pub struct OSInode {
    readable: bool,
    writable: bool,
    inner: UPIntrFreeCell<OSInodeInner>,
}

pub struct OSInodeInner {
    offset: usize,
    inode: Arc<Inode>,
}

impl OSInode {
    pub fn new(readable: bool, writable: bool, inode: Arc<Inode>) -> Self {
        Self {
            readable,
            writable,
            inner: unsafe { UPIntrFreeCell::new(OSInodeInner { offset: 0, inode }) },
        }
    }
    pub fn read_all(&self) -> Vec<u8> {
        let mut inner = self.inner.exclusive_access();
        let mut buffer = [0u8; 512];
        let mut v: Vec<u8> = Vec::new();
        loop {
            let len = inner.inode.read_at(inner.offset, &mut buffer);
            if len == 0 {
                break;
            }
            inner.offset += len;
            v.extend_from_slice(&buffer[..len]);
        }
        v
    }
}

lazy_static! {
    pub static ref ROOT_INODE: Arc<Inode> = {
        let efs = EasyFileSystem::open(BLOCK_DEVICE.clone());
        Arc::new(EasyFileSystem::root_inode(&efs))
    };
}

pub fn list_apps() {
    println!("/**** APPS ****");
    for app in ROOT_INODE.ls() {
        if !app.starts_with('.') {
            println!("{}", app);
        }
    }
    println!("**************/")
}

bitflags! {
    pub struct OpenFlags: u32 {
        const RDONLY = 0;
        const WRONLY = 1 << 0;
        const RDWR = 1 << 1;
        const CREATE = 1 << 9;
        const TRUNC = 1 << 10;
    }
}

impl OpenFlags {
    /// Do not check validity for simplicity
    /// Return (readable, writable)
    pub fn read_write(&self) -> (bool, bool) {
        if self.is_empty() {
            (true, false)
        } else if self.contains(Self::WRONLY) {
            (false, true)
        } else {
            (true, true)
        }
    }
}

pub fn open_file(name: &str, flags: OpenFlags) -> Option<Arc<OSInode>> {
    let (readable, writable) = flags.read_write();
    let name = name.trim_start_matches('/');
    if name.is_empty() || name == "." {
        // The root directory is a valid open target (needed by `ls /`).
        return Some(Arc::new(OSInode::new(
            readable,
            writable,
            Arc::clone(&ROOT_INODE),
        )));
    }
    if flags.contains(OpenFlags::CREATE) {
        if let Some(inode) = ROOT_INODE.find(name) {
            // clear size
            inode.clear();
            Some(Arc::new(OSInode::new(readable, writable, inode)))
        } else {
            // create file
            ROOT_INODE
                .create(name)
                .map(|inode| Arc::new(OSInode::new(readable, writable, inode)))
        }
    } else {
        ROOT_INODE.find(name).map(|inode| {
            if flags.contains(OpenFlags::TRUNC) {
                inode.clear();
            }
            Arc::new(OSInode::new(readable, writable, inode))
        })
    }
}

impl File for OSInode {
    fn readable(&self) -> bool {
        self.readable
    }
    fn writable(&self) -> bool {
        self.writable
    }
    fn read(&self, mut buf: UserBuffer) -> usize {
        let mut inner = self.inner.exclusive_access();
        let mut total_read_size = 0usize;
        for slice in buf.buffers.iter_mut() {
            let read_size = inner.inode.read_at(inner.offset, *slice);
            if read_size == 0 {
                break;
            }
            inner.offset += read_size;
            total_read_size += read_size;
        }
        total_read_size
    }
    fn write(&self, buf: UserBuffer) -> usize {
        let mut inner = self.inner.exclusive_access();
        let mut total_write_size = 0usize;
        for slice in buf.buffers.iter() {
            let write_size = inner.inode.write_at(inner.offset, *slice);
            assert_eq!(write_size, slice.len());
            inner.offset += write_size;
            total_write_size += write_size;
        }
        total_write_size
    }
    fn seek(&self, offset: isize, whence: usize) -> isize {
        let mut inner = self.inner.exclusive_access();
        let base = match whence {
            0 => 0,                           // SEEK_SET
            1 => inner.offset as isize,       // SEEK_CUR
            2 => inner.inode.size() as isize, // SEEK_END
            _ => return -22,                  // EINVAL
        };
        let new_offset = base + offset;
        if new_offset < 0 {
            return -22;
        }
        inner.offset = new_offset as usize;
        new_offset
    }
    fn metadata(&self) -> Option<FileMeta> {
        let inner = self.inner.exclusive_access();
        Some(FileMeta {
            size: inner.inode.size() as u64,
            is_dir: inner.inode.is_dir(),
        })
    }
    fn readdir(&self) -> Option<(usize, Vec<DirEntryInfo>)> {
        let inner = self.inner.exclusive_access();
        if !inner.inode.is_dir() {
            return None;
        }
        let entries = inner.inode.readdir();
        let start = inner.offset.min(entries.len());
        let infos = entries
            .into_iter()
            .skip(start)
            .map(|(name, ino, is_dir)| DirEntryInfo {
                ino: ino as u64,
                name,
                is_dir,
            })
            .collect();
        Some((start, infos))
    }
    fn set_offset(&self, offset: usize) {
        self.inner.exclusive_access().offset = offset;
    }
}
