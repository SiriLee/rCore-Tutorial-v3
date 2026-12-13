// Minimal Linux-ABI program: call a syscall number the kernel does not
// implement and check that the process receives -ENOSYS instead of killing
// the kernel.  This is the G2 failure-isolation acceptance program.
#![no_std]
#![no_main]

use core::arch::asm;
use core::panic::PanicInfo;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    exit(101)
}

fn write(fd: usize, buf: &[u8]) -> isize {
    let ret: isize;
    unsafe {
        asm!(
            "ecall",
            in("a7") 64usize,
            inlateout("a0") fd => ret,
            in("a1") buf.as_ptr(),
            in("a2") buf.len(),
            options(nostack),
        );
    }
    ret
}

fn syscall(nr: usize, arg0: usize) -> isize {
    let ret: isize;
    unsafe {
        asm!(
            "ecall",
            in("a7") nr,
            inlateout("a0") arg0 => ret,
            options(nostack),
        );
    }
    ret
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

#[no_mangle]
pub extern "C" fn _start() -> ! {
    write(1, b"min_eno: calling unimplemented syscall 9999\n");
    let ret = syscall(9999, 0);
    if ret == -38 {
        write(1, b"min_eno: got -ENOSYS, kernel still alive\n");
        exit(0)
    } else {
        write(1, b"min_eno: unexpected return value\n");
        exit(1)
    }
}
