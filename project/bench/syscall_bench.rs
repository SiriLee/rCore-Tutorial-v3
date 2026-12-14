#![no_std]
#![no_main]

use core::arch::asm;
use core::panic::PanicInfo;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    exit(101)
}

fn syscall(nr: usize, a0: usize) -> isize {
    let ret: isize;
    unsafe {
        asm!(
            "ecall",
            in("a7") nr,
            inlateout("a0") a0 => ret,
            options(nostack),
        );
    }
    ret
}

fn write(buf: &[u8]) {
    unsafe {
        asm!(
            "ecall",
            in("a7") 64usize,
            in("a0") 1usize,
            in("a1") buf.as_ptr(),
            in("a2") buf.len(),
            options(nostack),
        );
    }
}

fn print_num(mut n: usize) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    if n == 0 {
        write(b"0");
        return;
    }
    while n > 0 {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    write(&buf[i..]);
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

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let start = syscall(169, 0);
    let mut i = 0;
    while i < 500_000 {
        syscall(172, 0);
        i += 1;
    }
    let end = syscall(169, 0);
    write(b"BENCH_MS=");
    print_num((end - start) as usize);
    write(b"\n");
    exit(0)
}
