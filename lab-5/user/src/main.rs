#![no_std]
#![no_main]

use core::{arch::asm, panic::PanicInfo};

const SYS_COPYOUT: usize = 1;
const SYS_COPYIN: usize = 2;
const SYS_COPYINSTR: usize = 3;
const SYS_BRK: usize = 4;
const SYS_MMAP: usize = 5;
const SYS_MUNMAP: usize = 6;

#[inline(never)]
fn syscall(number: usize, arg0: usize, arg1: usize) -> isize {
    let mut result = arg0;
    unsafe {
        asm!("ecall", inlateout("a0") result, in("a1") arg1, in("a7") number);
    }
    result as isize
}

#[unsafe(link_section = ".text.entry")]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    // TODO(task 7): 按讲义从用户态验证复制、brk、栈增长、mmap 和 munmap。
    let _ = (
        syscall as fn(usize, usize, usize) -> isize,
        SYS_COPYOUT,
        SYS_COPYIN,
        SYS_COPYINSTR,
        SYS_BRK,
        SYS_MMAP,
        SYS_MUNMAP,
    );
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
