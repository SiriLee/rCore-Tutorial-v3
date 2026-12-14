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
const SYS_ALLOC_BLOCK: usize = 14;
const SYS_FREE_BLOCK: usize = 15;
const SYS_ALLOC_INODE: usize = 16;
const SYS_FREE_INODE: usize = 17;
const SYS_SHOW_BITMAP: usize = 18;
const SYS_GET_BLOCK: usize = 19;
const SYS_READ_BLOCK: usize = 20;
const SYS_WRITE_BLOCK: usize = 21;
const SYS_PUT_BLOCK: usize = 22;
const SYS_SHOW_BUFFER: usize = 23;
const SYS_FLUSH_BUFFER: usize = 24;
const SYS_LAB8_TEST: usize = 25;

const SYS_BRK: usize = 4;
const SYS_MMAP: usize = 5;

#[inline(always)]
fn syscall2(number: usize, arg0: usize, arg1: usize) -> isize {
    let mut result = arg0;
    unsafe {
        asm!("ecall", inlateout("a0") result, in("a1") arg1, in("a7") number,
            options(nostack));
    }
    result as isize
}

fn syscall(number: usize, arg0: usize) -> isize {
    syscall2(number, arg0, 0)
}

fn print_str(text: &'static [u8]) {
    if syscall(SYS_PRINT_STR, text.as_ptr() as usize) != 0 {
        fail();
    }
}

fn fail() -> ! {
    let _ = syscall(
        SYS_PRINT_STR,
        b"lab-6 user test: FAIL\n\0".as_ptr() as usize,
    );
    loop {
        core::hint::spin_loop();
    }
}

#[track_caller]
fn check(condition: bool) {
    if !condition {
        let _ = syscall(
            SYS_PRINT_INT,
            core::panic::Location::caller().line() as usize,
        );
        fail();
    }
}

fn wait_for(expected: usize) {
    let mut code = -1i32;
    let returned = syscall(SYS_WAIT, &mut code as *mut i32 as usize);
    check(returned == expected as isize && code == 1234);
}

fn work() {
    // 四条用户执行流都消耗一定 CPU 时间，供双 hart 时钟抢占检查。
    for _ in 0..5_000_000 {
        core::hint::spin_loop();
    }
}

fn child_body(heap: *mut u8, mapping: *mut u8) -> ! {
    check(syscall(SYS_GETPID, 0) > 1);
    unsafe {
        check(heap.read_volatile() == 0x5a && mapping.read_volatile() == 0xa5);
        heap.write_volatile(0x11);
        mapping.write_volatile(0x22);
    }
    print_str(b"lab-6 child running\n\0");
    work();
    check(syscall(SYS_SLEEP, 30) == 0);
    let _ = syscall(SYS_EXIT, 1234);
    fail()
}

#[unsafe(link_section = ".text.entry")]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    check(syscall(SYS_GETPID, 0) == 1);
    print_str(b"proczero: hello world!\n\0");

    let heap_base = syscall(SYS_BRK, 0);
    check(heap_base > 0);
    check(syscall(SYS_BRK, heap_base as usize + 4096) > 0);
    let heap = heap_base as *mut u8;
    let mapping = syscall2(SYS_MMAP, 0, 4096);
    check(mapping > 0);
    let mapping = mapping as *mut u8;
    unsafe {
        heap.write_volatile(0x5a);
        mapping.write_volatile(0xa5);
    }

    let first = syscall(SYS_FORK, 0);
    check(first >= 0);
    let second = syscall(SYS_FORK, 0);
    check(second >= 0);

    // One visible marker plus empty-string calls still exercise the print
    // sleeping lock without flooding the bounded QEMU acceptance window.
    print_str(b"lab-6 lock probe\n\0");
    for _ in 0..64 {
        print_str(b"\0");
    }

    if first == 0 {
        if second != 0 {
            wait_for(second as usize);
        }
        child_body(heap, mapping);
    }
    if second == 0 {
        child_body(heap, mapping);
    }

    // 根进程只等待自己的两个子进程；第一个子进程负责回收孙进程。
    check(first != second);
    work();
    let mut code = -1i32;
    let waited_a = syscall(SYS_WAIT, &mut code as *mut i32 as usize);
    check(code == 1234);
    code = -1;
    let waited_b = syscall(SYS_WAIT, &mut code as *mut i32 as usize);
    check(code == 1234);
    check((waited_a == first && waited_b == second) || (waited_a == second && waited_b == first));
    check(syscall(SYS_WAIT, 0) == -1);
    unsafe {
        check(heap.read_volatile() == 0x5a && mapping.read_volatile() == 0xa5);
    }
    print_str(b"lab-6 syscall test: PASS\n\0");
    disk_tests();
    check(syscall(SYS_LAB8_TEST, 0) == 0);
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo<'_>) -> ! {
    fail()
}

fn disk_tests() {
    check(syscall(SYS_GET_BLOCK, usize::MAX) == -1);
    check(syscall(SYS_SHOW_BITMAP, 2) == -1);
    // Lab 8 images start with the root directory and two sample files, so the
    // regression compares allocation deltas instead of absolute counts.
    let old_inodes = syscall(SYS_SHOW_BITMAP, 0);
    let old_blocks = syscall(SYS_SHOW_BITMAP, 1);
    check(old_inodes >= 3 && old_blocks >= 3);
    let block = syscall(SYS_ALLOC_BLOCK, 0);
    let inode = syscall(SYS_ALLOC_INODE, 0);
    check(block > 0 && inode >= 0);
    check(syscall(SYS_SHOW_BITMAP, 0) == old_inodes + 1);
    check(syscall(SYS_SHOW_BITMAP, 1) == old_blocks + 1);
    print_str(b"lab-7 bitmap allocation test: PASS\n\0");

    let handle = syscall(SYS_GET_BLOCK, block as usize);
    check(handle > 0);
    check(syscall2(SYS_READ_BLOCK, handle as usize, 0) == -1);
    check(syscall2(SYS_WRITE_BLOCK, handle as usize, 0) == -1);
    let mut written = [0u8; 4096];
    written[0..8].copy_from_slice(b"LAB7DATA");
    check(syscall2(SYS_WRITE_BLOCK, handle as usize, written.as_ptr() as usize) == 0);
    check(syscall(SYS_PUT_BLOCK, handle as usize) == 0);
    let _ = syscall(SYS_FLUSH_BUFFER, 8);
    let handle = syscall(SYS_GET_BLOCK, block as usize);
    check(handle > 0);
    let mut read = [0u8; 4096];
    check(syscall2(SYS_READ_BLOCK, handle as usize, read.as_mut_ptr() as usize) == 0);
    check(read == written);
    check(syscall(SYS_PUT_BLOCK, handle as usize) == 0);
    print_str(b"lab-7 persistent read-write test: PASS\n\0");

    let h1 = syscall(SYS_GET_BLOCK, block as usize);
    let h2 = syscall(SYS_GET_BLOCK, block as usize);
    check(h1 > 0 && h1 == h2);
    let counts = syscall(SYS_SHOW_BUFFER, 0) as usize;
    check((counts >> 16) >= 1);
    check(syscall(SYS_PUT_BLOCK, h1 as usize) == 0);
    check(syscall(SYS_PUT_BLOCK, h2 as usize) == 0);
    print_str(b"lab-7 buffer cache test: PASS\n\0");

    check(syscall(SYS_FREE_INODE, inode as usize) == 0);
    check(syscall(SYS_FREE_BLOCK, block as usize) == 0);
    check(syscall(SYS_FREE_INODE, inode as usize) == -1);
    check(syscall(SYS_FREE_BLOCK, block as usize) == -1);
    check(syscall(SYS_SHOW_BITMAP, 0) == old_inodes);
    check(syscall(SYS_SHOW_BITMAP, 1) == old_blocks);
    print_str(b"lab-7 user syscall test: PASS\n\0");
}
