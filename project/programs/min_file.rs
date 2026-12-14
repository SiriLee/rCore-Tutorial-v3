// Linux-ABI file test: openat/create/write/lseek/read/fstat/getdents64/close.
// This exercises the G3 file-system compatibility calls without depending on
// a libc startup path.
#![no_std]
#![no_main]

use core::arch::asm;
use core::convert::TryInto;
use core::ffi::c_void;
use core::panic::PanicInfo;

#[no_mangle]
pub unsafe extern "C" fn memset(s: *mut c_void, c: i32, n: usize) -> *mut c_void {
    let s = s as *mut u8;
    let mut i = 0;
    while i < n {
        core::ptr::write_volatile(s.add(i), c as u8);
        i += 1;
    }
    s as *mut c_void
}

#[no_mangle]
pub extern "C" fn rust_eh_personality() {}

const AT_FDCWD: isize = -100;
const O_RDONLY: usize = 0;
const O_RDWR: usize = 2;
const O_CREAT: usize = 0x40;
const O_TRUNC: usize = 0x200;
const O_DIRECTORY: usize = 0x10000;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    exit(101)
}

fn syscall6(nr: usize, a0: usize, a1: usize, a2: usize, a3: usize, a4: usize, a5: usize) -> isize {
    let ret: isize;
    unsafe {
        asm!(
            "ecall",
            in("a7") nr,
            inlateout("a0") a0 => ret,
            in("a1") a1,
            in("a2") a2,
            in("a3") a3,
            in("a4") a4,
            in("a5") a5,
            options(nostack),
        );
    }
    ret
}

fn openat(dirfd: isize, path: &[u8], flags: usize, mode: usize) -> isize {
    syscall6(56, dirfd as usize, path.as_ptr() as usize, flags, mode, 0, 0)
}

fn close(fd: usize) -> isize {
    syscall6(57, fd, 0, 0, 0, 0, 0)
}

fn read(fd: usize, buf: &mut [u8]) -> isize {
    syscall6(63, fd, buf.as_mut_ptr() as usize, buf.len(), 0, 0, 0)
}

fn write(fd: usize, buf: &[u8]) -> isize {
    syscall6(64, fd, buf.as_ptr() as usize, buf.len(), 0, 0, 0)
}

fn lseek(fd: usize, offset: isize, whence: usize) -> isize {
    syscall6(62, fd, offset as usize, whence, 0, 0, 0)
}

fn fstat(fd: usize, statbuf: &mut [u8; 128]) -> isize {
    syscall6(80, fd, statbuf.as_mut_ptr() as usize, 0, 0, 0, 0)
}

fn getdents64(fd: usize, buf: &mut [u8]) -> isize {
    syscall6(61, fd, buf.as_mut_ptr() as usize, buf.len(), 0, 0, 0)
}

fn exit(code: i32) -> ! {
    unsafe {
        asm!(
            "ecall",
            in("a7") 93usize,
            in("a0") code as usize,
            options(noreturn, nostack),
        );
    }
}

fn fail(msg: &[u8]) -> ! {
    write(1, b"min_file: FAIL: ");
    write(1, msg);
    write(1, b"\n");
    exit(1)
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    let path = b"/filex\0";
    let fd = openat(AT_FDCWD, path, O_CREAT | O_RDWR | O_TRUNC, 0o644);
    if fd < 0 {
        fail(b"openat create");
    }
    if write(fd as usize, b"hello") != 5 {
        fail(b"write");
    }
    close(fd as usize);

    let fd = openat(AT_FDCWD, path, O_RDONLY, 0);
    if fd < 0 {
        fail(b"openat read");
    }
    let mut statbuf = [0u8; 128];
    if fstat(fd as usize, &mut statbuf) != 0 {
        fail(b"fstat");
    }
    let size = u64::from_le_bytes(statbuf[48..56].try_into().unwrap());
    if size != 5 {
        fail(b"fstat size");
    }
    let mode = u32::from_le_bytes(statbuf[16..20].try_into().unwrap());
    if mode & 0o170000 != 0o100000 {
        fail(b"fstat file type");
    }
    let mut buf = [0u8; 8];
    if read(fd as usize, &mut buf) != 5 || &buf[..5] != b"hello" {
        fail(b"read");
    }
    if lseek(fd as usize, 0, 0) != 0 {
        fail(b"lseek");
    }
    let mut buf2 = [0u8; 8];
    if read(fd as usize, &mut buf2) != 5 || &buf2[..5] != b"hello" {
        fail(b"read after lseek");
    }
    close(fd as usize);

    let root = openat(AT_FDCWD, b"/\0", O_RDONLY | O_DIRECTORY, 0);
    if root < 0 {
        fail(b"openat root");
    }
    let mut root_stat = [0u8; 128];
    if fstat(root as usize, &mut root_stat) != 0 {
        fail(b"fstat root");
    }
    let root_mode = u32::from_le_bytes(root_stat[16..20].try_into().unwrap());
    if root_mode & 0o170000 != 0o040000 {
        fail(b"fstat root type");
    }
    let mut found = false;
    loop {
        let mut dirbuf = [0u8; 1024];
        let n = getdents64(root as usize, &mut dirbuf);
        if n < 0 {
            fail(b"getdents64");
        }
        if n == 0 {
            break;
        }
        let mut pos = 0usize;
        while pos < n as usize {
            let reclen =
                u16::from_le_bytes(dirbuf[pos + 16..pos + 18].try_into().unwrap()) as usize;
            let name_start = pos + 19;
            let mut name_end = name_start;
            while dirbuf[name_end] != 0 {
                name_end += 1;
            }
            if &dirbuf[name_start..name_end] == b"filex" {
                found = true;
            }
            pos += reclen;
        }
        if found {
            break;
        }
    }
    close(root as usize);
    if !found {
        fail(b"getdents64 did not list filex");
    }

    write(1, b"min_file: openat/write/lseek/read/fstat/getdents64 passed\n");
    exit(0)
}
