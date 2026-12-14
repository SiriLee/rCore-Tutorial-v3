// Linux-ABI process test: clone(SIGCHLD), execve(/min_eno), wait4.
#![no_std]
#![no_main]

use core::arch::asm;
use core::panic::PanicInfo;

const SIGCHLD: usize = 17;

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

fn write(fd: usize, buf: &[u8]) -> isize {
    syscall6(64, fd, buf.as_ptr() as usize, buf.len(), 0, 0, 0)
}

fn clone(flags: usize) -> isize {
    syscall6(220, flags, 0, 0, 0, 0, 0)
}

fn execve(path: &[u8], argv: &[*const u8], envp: &[*const u8]) -> isize {
    syscall6(
        221,
        path.as_ptr() as usize,
        argv.as_ptr() as usize,
        envp.as_ptr() as usize,
        0,
        0,
        0,
    )
}

fn wait4(pid: isize, status: &mut i32) -> isize {
    syscall6(260, pid as usize, status as *mut i32 as usize, 0, 0, 0, 0)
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
    write(1, b"min_proc: FAIL: ");
    write(1, msg);
    write(1, b"\n");
    exit(1)
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    let pid = clone(SIGCHLD);
    if pid < 0 {
        fail(b"clone");
    }
    if pid == 0 {
        let path = b"/min_eno\0";
        let argv = [path.as_ptr(), core::ptr::null()];
        let envp = [b"MIN_PROC=1\0".as_ptr(), core::ptr::null()];
        let ret = execve(path, &argv, &envp);
        if ret < 0 {
            fail(b"execve");
        }
        fail(b"execve returned");
    }

    let mut status: i32 = -1;
    let waited = wait4(pid, &mut status);
    if waited != pid {
        fail(b"wait4 pid");
    }
    if status != 0 {
        fail(b"wait4 status");
    }
    write(1, b"min_proc: clone/execve/wait4 passed\n");
    exit(0)
}
