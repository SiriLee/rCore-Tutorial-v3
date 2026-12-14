mod inode;
mod pipe;
mod stdio;

use crate::mm::UserBuffer;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Copy, Clone)]
pub struct FileMeta {
    pub size: u64,
    pub is_dir: bool,
}

pub struct DirEntryInfo {
    pub ino: u64,
    pub name: String,
    pub is_dir: bool,
}

pub trait File: Send + Sync {
    fn readable(&self) -> bool;
    fn writable(&self) -> bool;
    fn read(&self, buf: UserBuffer) -> usize;
    fn write(&self, buf: UserBuffer) -> usize;
    /// Move the file offset.  Character devices and pipes reject seeking.
    fn seek(&self, _offset: isize, _whence: usize) -> isize {
        -1
    }
    /// Metadata used by `fstat`/`newfstatat`.
    fn metadata(&self) -> Option<FileMeta> {
        Some(FileMeta {
            size: 0,
            is_dir: false,
        })
    }
    /// Return `(start_offset, entries_from_that_offset)` for a directory.
    fn readdir(&self) -> Option<(usize, Vec<DirEntryInfo>)> {
        None
    }
    fn set_offset(&self, _offset: usize) {}
}

pub use inode::{OpenFlags, list_apps, open_file};
pub use pipe::make_pipe;
pub use stdio::{Stdin, Stdout};
