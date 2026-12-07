#![no_std]
#![no_main]

use core::{arch::asm, panic::PanicInfo};

const SYS_PRINT_STR: usize = 7;
const SYS_PRINT_INT: usize = 8;
const SYS_GETPID: usize = 9;
const SYS_FORK: usize = 10;
const SYS_WAIT: usize = 11;
const SYS_EXIT: usize = 12;
const SYS_SLEEP: usize = 13;

#[inline(always)]
fn syscall(number: usize, arg0: usize) -> isize {
    let mut result = arg0;
    unsafe {
        asm!(
            "ecall",
            inlateout("a0") result,
            in("a7") number,
            options(nostack),
        );
    }
    result as isize
}

fn print_str(text: &'static [u8]) -> isize {
    syscall(SYS_PRINT_STR, text.as_ptr() as usize)
}

#[unsafe(link_section = ".text.entry")]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    // TODO(task 7): 按讲义依次完成 PID、fork、wait/exit 和 sleep 用户测试。
    let _ = print_str(b"lab-6 user starter\0");
    let _ = syscall(SYS_GETPID, 0);
    let _ = (SYS_PRINT_INT, SYS_FORK, SYS_WAIT, SYS_EXIT, SYS_SLEEP);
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
