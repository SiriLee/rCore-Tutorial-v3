//! Linux ABI compatibility calls.
//!
//! The goal is not to implement all of Linux, but to provide the calls a
//! static musl program needs at startup.  Calls that are not implemented yet
//! return `-ENOSYS` so that a missing feature only affects the calling
//! process.

use super::fs::{sys_close, sys_dup, sys_read, sys_write};
use super::process::{sys_execve, sys_exit, sys_fork, sys_getpid};
use crate::config::PAGE_SIZE;
use crate::fs::{File, FileMeta, OpenFlags, open_file};
use crate::mm::{
    MapArea, MapPermission, MapType, UserBuffer, translated_byte_buffer, translated_ref,
    translated_refmut, translated_str,
};
use crate::task::{current_process, current_user_token, suspend_current_and_run_next};
use crate::timer::get_time_ms;
use alloc::sync::Arc;
use alloc::vec::Vec;

pub const ENOSYS: isize = 38;
const ENOENT: isize = 2;
const EBADF: isize = 9;
const EINVAL: isize = 22;
const ENOTDIR: isize = 20;
const ESPIPE: isize = 29;
const ECHILD: isize = 10;
const ERANGE: isize = 34;
const AT_FDCWD: isize = -100;
const LINUX_SYSCALL_TRACE: bool = false;

const O_WRONLY: usize = 0x1;
const O_RDWR: usize = 0x2;
const O_CREAT: usize = 0x40;
const O_TRUNC: usize = 0x200;
const O_APPEND: usize = 0x400;

#[repr(C)]
pub struct LinuxIovec {
    pub base: usize,
    pub len: usize,
}

#[repr(C)]
pub struct LinuxTimeSpec {
    pub tv_sec: i64,
    pub tv_nsec: i64,
}

#[repr(C)]
pub struct LinuxRlimit {
    pub cur: u64,
    pub max: u64,
}

/// Translate rCore's generic `-1` failure into a Linux `-errno`.  The
/// compatibility layer does not yet distinguish all error causes; callers
/// that need a precise code handle it themselves.
fn linux_result(ret: isize) -> isize {
    if ret < 0 { -EBADF } else { ret }
}

pub fn syscall_linux(syscall_id: usize, args: [usize; 6]) -> isize {
    let ret = match syscall_id {
        // getcwd(buf, size)
        17 => sys_getcwd(args[0] as *mut u8, args[1]),
        // dup(fd)
        23 => sys_dup(args[0]),
        // fcntl(fd, cmd, arg)
        25 => sys_fcntl(args[0], args[1], args[2]),
        // openat(dirfd, path, flags, mode)
        56 => sys_openat(
            args[0] as isize,
            args[1] as *const u8,
            args[2] as u32,
            args[3] as u32,
        ),
        // close(fd)
        57 => linux_result(sys_close(args[0])),
        // getdents64(fd, dirp, count)
        61 => sys_getdents64(args[0], args[1] as *mut u8, args[2]),
        // lseek(fd, offset, whence)
        62 => sys_lseek(args[0], args[1] as isize, args[2] as usize),
        // read(fd, buf, len)
        63 => linux_result(sys_read(args[0], args[1] as *const u8, args[2])),
        // write(fd, buf, len)
        64 => linux_result(sys_write(args[0], args[1] as *const u8, args[2])),
        // writev(fd, iov, iovcnt)
        66 => sys_writev(args[0], args[1] as *const LinuxIovec, args[2]),
        // set_robust_list(head, len): the kernel does not track robust futexes
        73 => 0,
        // newfstatat(dirfd, path, statbuf, flags)
        79 => sys_newfstatat(
            args[0] as isize,
            args[1] as *const u8,
            args[2] as *mut u8,
            args[3],
        ),
        // fstat(fd, statbuf)
        80 => sys_fstat(args[0], args[1] as *mut u8),
        // exit/exit_group
        93 | 94 => {
            if LINUX_SYSCALL_TRACE {
                println!("[linux] exit code {}", args[0] as i32);
            }
            sys_exit(args[0] as i32)
        }
        // set_tid_address(tidptr): return the caller's tid
        96 => current_process().getpid() as isize,
        // clock_gettime(clockid, timespec)
        113 => sys_clock_gettime(args[0], args[1] as *mut LinuxTimeSpec),
        // tkill(tid, sig): minimal stub
        130 => 0,
        // sigaltstack: minimal stub
        132 => 0,
        // rt_sigaction: minimal stub
        134 => 0,
        // rt_sigprocmask(how, set, oldset, sigsetsize)
        135 => sys_rt_sigprocmask(args[1], args[2]),
        // getrlimit(resource, rlimit)
        163 => sys_getrlimit(args[0], args[1] as *mut LinuxRlimit),
        // getpid / getppid
        172 => sys_getpid(),
        173 => sys_getppid(),
        // getuid / geteuid / getgid / getegid
        174..=177 => 0,
        // sysinfo: not implemented yet
        179 => -ENOSYS,
        // brk(addr)
        214 => sys_brk(args[0]),
        // munmap(addr, len): minimal stub
        215 => 0,
        // mremap: not implemented yet
        216 => -ENOSYS,
        // mmap(addr, len, prot, flags, fd, offset)
        222 => sys_mmap(
            args[0],
            args[1],
            args[2],
            args[3],
            args[4] as isize,
            args[5],
        ),
        // mprotect(addr, len, prot): minimal stub
        226 => 0,
        // clone(flags, stack, ptid, tls, ctid): fork-like subset
        220 => sys_clone(args[0], args[1]),
        // execve(path, argv, envp)
        221 => sys_execve(
            args[0] as *const u8,
            args[1] as *const usize,
            args[2] as *const usize,
        ),
        // wait4(pid, status, options, rusage)
        260 => sys_wait4(args[0] as isize, args[1] as *mut i32, args[2]),
        _ => {
            if LINUX_SYSCALL_TRACE {
                println!(
                    "[linux] unimplemented syscall nr={} args={:x?}",
                    syscall_id, args
                );
            }
            -ENOSYS
        }
    };
    if LINUX_SYSCALL_TRACE {
        println!(
            "[linux] nr={} a0={:#x} a1={:#x} a2={:#x} ret={}",
            syscall_id, args[0], args[1], args[2], ret
        );
    }
    ret
}

fn sys_getcwd(buf: *mut u8, size: usize) -> isize {
    // rCore has no per-process current working directory yet; the root is the
    // only representable directory.  The acceptance path uses absolute paths.
    if size < 2 {
        return -ERANGE;
    }
    let token = current_user_token();
    *translated_refmut(token, buf) = b'/' as u8;
    *translated_refmut(token, (buf as usize + 1) as *mut u8) = 0;
    2
}

fn sys_fcntl(fd: usize, cmd: usize, _arg: usize) -> isize {
    match cmd {
        // F_DUPFD / F_DUPFD_CLOEXEC
        0 | 1030 => sys_dup(fd),
        // F_GETFD / F_SETFD / F_GETFL / F_SETFL
        1 | 2 | 3 | 4 => 0,
        _ => -EINVAL,
    }
}

fn sys_rt_sigprocmask(_set: usize, oldset: usize) -> isize {
    // The current rCore signal model only has a process-wide pending bitmask;
    // there is no blocked mask yet.  Report an empty old mask so libc startup
    // can proceed.
    if oldset != 0 {
        let token = current_user_token();
        for i in 0..8 {
            *translated_refmut(token, (oldset + i) as *mut u8) = 0;
        }
    }
    0
}

fn sys_openat(dirfd: isize, path: *const u8, flags: u32, _mode: u32) -> isize {
    let token = current_user_token();
    let path_str = translated_str(token, path);
    if dirfd != AT_FDCWD && !path_str.starts_with('/') {
        // Opening relative to a directory fd needs a path walk starting at
        // that inode; this is not implemented yet.
        return -ENOSYS;
    }
    let flags = flags as usize;
    let mut rc_flags = OpenFlags::empty();
    match flags & 0x3 {
        O_WRONLY => rc_flags |= OpenFlags::WRONLY,
        O_RDWR => rc_flags |= OpenFlags::RDWR,
        _ => {}
    }
    if flags & O_CREAT != 0 {
        rc_flags |= OpenFlags::CREATE;
    }
    if flags & O_TRUNC != 0 {
        rc_flags |= OpenFlags::TRUNC;
    }
    if flags & O_APPEND != 0 {
        // A single append offset is not represented in OSInode yet; plain
        // write-only opens still work for the current acceptance programs.
    }
    if let Some(inode) = open_file(path_str.as_str(), rc_flags) {
        let process = current_process();
        let mut inner = process.inner_exclusive_access();
        let fd = inner.alloc_fd();
        inner.fd_table[fd] = Some(inode);
        fd as isize
    } else {
        -ENOENT
    }
}

fn fd_file(fd: usize) -> Option<Arc<dyn File + Send + Sync>> {
    current_process()
        .inner_exclusive_access()
        .fd_table
        .get(fd)
        .and_then(|file| file.as_ref().cloned())
}

fn sys_lseek(fd: usize, offset: isize, whence: usize) -> isize {
    let Some(file) = fd_file(fd) else {
        return -EBADF;
    };
    let ret = file.seek(offset, whence);
    match ret {
        -1 => -ESPIPE,
        -22 => -EINVAL,
        _ => ret,
    }
}

fn put_u16(buf: &mut [u8], offset: usize, value: u16) {
    buf[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(buf: &mut [u8], offset: usize, value: u32) {
    buf[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(buf: &mut [u8], offset: usize, value: u64) {
    buf[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

/// Write the RISC-V Linux `struct stat` layout.  The structure is 128 bytes
/// on the 64-bit generic ABI.
fn write_stat(token: usize, statbuf: *mut u8, meta: FileMeta) {
    let mut raw = [0u8; 128];
    put_u64(&mut raw, 0, 0); // st_dev
    put_u64(&mut raw, 8, 0); // st_ino
    let mode = if meta.is_dir { 0o040755 } else { 0o100644 };
    put_u32(&mut raw, 16, mode);
    put_u32(&mut raw, 20, 1); // st_nlink
    put_u32(&mut raw, 24, 0); // st_uid
    put_u32(&mut raw, 28, 0); // st_gid
    put_u64(&mut raw, 32, 0); // st_rdev
    put_u64(&mut raw, 48, meta.size as u64);
    put_u32(&mut raw, 56, 512); // st_blksize
    put_u64(&mut raw, 64, meta.size.div_ceil(512));
    for (i, byte) in raw.iter().enumerate() {
        *translated_refmut(token, (statbuf as usize + i) as *mut u8) = *byte;
    }
}

fn sys_fstat(fd: usize, statbuf: *mut u8) -> isize {
    let Some(file) = fd_file(fd) else {
        return -EBADF;
    };
    let meta = file.metadata().unwrap_or(FileMeta {
        size: 0,
        is_dir: false,
    });
    write_stat(current_user_token(), statbuf, meta);
    0
}

fn sys_newfstatat(dirfd: isize, path: *const u8, statbuf: *mut u8, _flags: usize) -> isize {
    let token = current_user_token();
    let path = translated_str(token, path);
    if path.is_empty() {
        return -ENOENT;
    }
    if dirfd != AT_FDCWD && !path.starts_with('/') {
        return -ENOSYS;
    }
    let normalized = path.trim_start_matches('/');
    let inode = if normalized.is_empty() || normalized == "." {
        open_file("/", OpenFlags::RDONLY)
    } else {
        open_file(normalized, OpenFlags::RDONLY)
    };
    let Some(inode) = inode else {
        return -ENOENT;
    };
    let meta = inode.metadata().unwrap_or(FileMeta {
        size: 0,
        is_dir: false,
    });
    write_stat(token, statbuf, meta);
    0
}

fn sys_getdents64(fd: usize, dirp: *mut u8, count: usize) -> isize {
    let Some(file) = fd_file(fd) else {
        return -EBADF;
    };
    let Some((start, entries)) = file.readdir() else {
        return -ENOTDIR;
    };
    let mut buf: Vec<u8> = Vec::new();
    let mut packed = 0usize;
    for (i, entry) in entries.iter().enumerate() {
        let reclen = (19 + entry.name.len() + 1 + 7) & !7;
        if buf.len() + reclen > count {
            if packed == 0 {
                return -EINVAL;
            }
            break;
        }
        let off = buf.len();
        buf.resize(off + 8, 0);
        put_u64(&mut buf, off, entry.ino);
        let off = buf.len();
        buf.resize(off + 8, 0);
        put_u64(&mut buf, off, (start + i + 1) as u64);
        let off = buf.len();
        buf.resize(off + 2, 0);
        put_u16(&mut buf, off, reclen as u16);
        buf.push(if entry.is_dir { 4 } else { 8 });
        buf.extend_from_slice(entry.name.as_bytes());
        buf.push(0);
        while buf.len() % 8 != 0 {
            buf.push(0);
        }
        packed += 1;
    }
    let token = current_user_token();
    for (i, byte) in buf.iter().enumerate() {
        *translated_refmut(token, (dirp as usize + i) as *mut u8) = *byte;
    }
    if packed != 0 {
        file.set_offset(start + packed);
    }
    buf.len() as isize
}

fn sys_writev(fd: usize, iov: *const LinuxIovec, iovcnt: usize) -> isize {
    let Some(file) = fd_file(fd) else {
        return -EBADF;
    };
    let token = current_user_token();
    let mut buffers = Vec::new();
    for i in 0..iovcnt {
        let entry = translated_ref(token, unsafe { iov.add(i) });
        if entry.len == 0 {
            continue;
        }
        buffers.extend(translated_byte_buffer(
            token,
            entry.base as *const u8,
            entry.len,
        ));
    }
    file.write(UserBuffer::new(buffers)) as isize
}

fn sys_clock_gettime(_clockid: usize, ts: *mut LinuxTimeSpec) -> isize {
    let ms = get_time_ms();
    let token = current_user_token();
    *translated_refmut(token, ts) = LinuxTimeSpec {
        tv_sec: (ms / 1000) as i64,
        tv_nsec: ((ms % 1000) * 1_000_000) as i64,
    };
    0
}

fn sys_getrlimit(_resource: usize, rlim: *mut LinuxRlimit) -> isize {
    let token = current_user_token();
    *translated_refmut(token, rlim) = LinuxRlimit {
        cur: 8 * 1024 * 1024,
        max: 8 * 1024 * 1024,
    };
    0
}

fn sys_getppid() -> isize {
    let process = current_process();
    let parent = process
        .inner_exclusive_access()
        .parent
        .as_ref()
        .and_then(|parent| parent.upgrade());
    parent.map(|parent| parent.getpid() as isize).unwrap_or(0)
}

fn sys_clone(flags: usize, child_stack: usize) -> isize {
    const CLONE_VM: usize = 0x100;
    const CLONE_THREAD: usize = 0x10000;
    if flags & (CLONE_VM | CLONE_THREAD) != 0 || child_stack != 0 {
        // Threads need a shared address space and a separate stack; the
        // compatibility layer currently only supports fork-like clones.
        return -ENOSYS;
    }
    sys_fork()
}

fn sys_wait4(pid: isize, status: *mut i32, options: usize) -> isize {
    const WNOHANG: usize = 1;
    loop {
        let process = current_process();
        let mut inner = process.inner_exclusive_access();
        let has_child = inner
            .children
            .iter()
            .any(|child| pid <= 0 || child.getpid() as isize == pid);
        if !has_child {
            return -ECHILD;
        }
        let zombie = inner.children.iter().enumerate().find(|(_, child)| {
            (pid <= 0 || child.getpid() as isize == pid) && child.inner_exclusive_access().is_zombie
        });
        if let Some((index, _)) = zombie {
            let child = inner.children.remove(index);
            let child_pid = child.getpid();
            let exit_code = child.inner_exclusive_access().exit_code;
            if !status.is_null() {
                let encoded = if exit_code < 0 {
                    (-exit_code) & 0x7f
                } else {
                    (exit_code & 0xff) << 8
                };
                *translated_refmut(inner.memory_set.token(), status) = encoded;
            }
            return child_pid as isize;
        }
        drop(inner);
        if options & WNOHANG != 0 {
            return 0;
        }
        suspend_current_and_run_next();
    }
}

fn sys_brk(new_break: usize) -> isize {
    let process = current_process();
    let mut inner = process.inner_exclusive_access();
    let old_break = inner.program_break;
    if new_break == 0 {
        return old_break as isize;
    }
    let old_page = (old_break + PAGE_SIZE - 1) & !(PAGE_SIZE - 1);
    let new_page = (new_break + PAGE_SIZE - 1) & !(PAGE_SIZE - 1);
    if new_page > inner.heap_limit {
        return old_break as isize;
    }
    if new_page < old_page {
        // Mapping is not torn down yet; refusing to move to a lower page
        // avoids double-mapping the range on a later grow.
        return old_break as isize;
    }
    if new_page > old_page {
        let area = MapArea::new(
            old_page.into(),
            new_page.into(),
            MapType::Framed,
            MapPermission::U | MapPermission::R | MapPermission::W,
        );
        inner.memory_set.push(area, None);
    }
    inner.program_break = new_break;
    new_break as isize
}

const PROT_READ: usize = 1;
const PROT_WRITE: usize = 2;
const PROT_EXEC: usize = 4;
const MAP_ANONYMOUS: usize = 0x20;

fn sys_mmap(addr: usize, len: usize, prot: usize, flags: usize, fd: isize, offset: usize) -> isize {
    if len == 0 {
        return -EINVAL;
    }
    if fd != -1 && flags & MAP_ANONYMOUS == 0 {
        return -ENOSYS;
    }
    if flags & MAP_ANONYMOUS != 0 && offset != 0 {
        return -EINVAL;
    }
    let len = (len + PAGE_SIZE - 1) & !(PAGE_SIZE - 1);
    let process = current_process();
    let mut inner = process.inner_exclusive_access();
    // A hint (including MAP_FIXED) may point into an existing heap or stack
    // mapping.  The prototype always allocates from its own mmap region;
    // callers that truly require a fixed address are not supported yet.
    let _ = addr;
    let start = (inner.mmap_base + PAGE_SIZE - 1) & !(PAGE_SIZE - 1);
    inner.mmap_base = start + len;
    let mut perm = MapPermission::U;
    if prot & PROT_READ != 0 {
        perm |= MapPermission::R;
    }
    if prot & PROT_WRITE != 0 {
        perm |= MapPermission::W;
    }
    if prot & PROT_EXEC != 0 {
        perm |= MapPermission::X;
    }
    let area = MapArea::new(start.into(), (start + len).into(), MapType::Framed, perm);
    inner.memory_set.push(area, None);
    start as isize
}
