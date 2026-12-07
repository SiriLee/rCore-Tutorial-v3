#![no_std]
#![no_main]

use core::{arch::asm, panic::PanicInfo};

const SYS_BRK: usize = 4;
const SYS_MMAP: usize = 5;
const SYS_PRINT_STR: usize = 7;
const SYS_PRINT_INT: usize = 8;
const SYS_GETPID: usize = 9;
const SYS_FORK: usize = 10;
const SYS_WAIT: usize = 11;
const SYS_EXIT: usize = 12;
const SYS_SLEEP: usize = 13;

const PAGE_SIZE: usize = 4096;

#[inline(never)]
fn syscall(number: usize, arg0: usize, arg1: usize, arg2: usize) -> isize {
    let mut result = arg0;
    unsafe {
        asm!(
            "ecall",
            inlateout("a0") result,
            in("a1") arg1,
            in("a2") arg2,
            in("a7") number,
        );
    }
    result as isize
}

fn print(text: &'static [u8]) -> isize {
    syscall(SYS_PRINT_STR, text.as_ptr() as usize, 0, 0)
}

fn print_int(value: isize) {
    let _ = syscall(SYS_PRINT_INT, value as usize, 0, 0);
}

fn getpid() -> isize {
    syscall(SYS_GETPID, 0, 0, 0)
}

fn fork() -> isize {
    syscall(SYS_FORK, 0, 0, 0)
}

fn wait(exit_code: *mut i32) -> isize {
    syscall(SYS_WAIT, exit_code as usize, 0, 0)
}

fn exit(code: i32) -> ! {
    let _ = syscall(SYS_EXIT, code as usize, 0, 0);
    loop {
        core::hint::spin_loop();
    }
}

fn sleep(ticks: usize) -> isize {
    syscall(SYS_SLEEP, ticks, 0, 0)
}

fn brk(new_top: usize) -> isize {
    syscall(SYS_BRK, new_top, 0, 0)
}

fn mmap(begin: usize, len: usize) -> isize {
    syscall(SYS_MMAP, begin, len, 0)
}

/// Stop at the first failed assertion. The unknown syscall number carries the
/// source line to the kernel, which prints it without panicking.
#[track_caller]
fn check(condition: bool) {
    if condition {
        return;
    }
    let line = core::panic::Location::caller().line() as usize;
    unsafe {
        asm!("ecall", in("a0") line, in("a7") 0usize);
    }
    loop {
        core::hint::spin_loop();
    }
}

#[inline(never)]
fn busy(iterations: u64) {
    let mut value: u64 = 0x9e37_79b9_7f4a_7c15;
    for _ in 0..iterations {
        value = value
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
    }
    core::hint::black_box(value);
}

fn verify_pre_fork(marker: *const u64, heap_word: *mut u64, mapped_word: *mut u64) {
    check(unsafe { marker.read_volatile() } == 0x5a5a_1234_5678_9abc);
    check(unsafe { heap_word.read_volatile() } == 0xdead_beef_cafe_babe);
    check(unsafe { mapped_word.read_volatile() } == 0xfeed_face_0bad_f00d);
}

/// Two forks create four flows: root, child A, grandchild C and child B.
/// A waits C, the root waits A and B; every child exits with 1234.
fn four_flows(marker: *const u64, heap_word: *mut u64, mapped_word: *mut u64) {
    let first = fork();
    check(first >= 0);
    if first == 0 {
        let second = fork();
        check(second >= 0);
        if second == 0 {
            verify_pre_fork(marker, heap_word, mapped_word);
            busy(8_000_000);
            unsafe {
                heap_word.write_volatile(0x1111_2222_3333_4444);
                mapped_word.write_volatile(0x5555_6666_7777_8888);
            }
            exit(1234);
        } else {
            let mut code: i32 = -1;
            let reaped = wait(&mut code as *mut i32);
            check(reaped == second);
            check(code == 1234);
            exit(1234);
        }
    } else {
        let second = fork();
        check(second >= 0);
        if second == 0 {
            verify_pre_fork(marker, heap_word, mapped_word);
            busy(8_000_000);
            exit(1234);
        } else {
            let mut code: i32 = -1;
            let one = wait(&mut code as *mut i32);
            check(one > 0);
            check(code == 1234);
            let two = wait(&mut code as *mut i32);
            check(two > 0);
            check(code == 1234);
            check(one != two);
            // Children modified their private copies only.
            verify_pre_fork(marker, heap_word, mapped_word);
        }
    }
}

/// Two children sleep for different numbers of ticks; the root blocks in wait
/// until both have exited.
fn sleep_phase() {
    let slow = fork();
    check(slow >= 0);
    if slow == 0 {
        check(sleep(30) == 0);
        exit(1234);
    }
    let fast = fork();
    check(fast >= 0);
    if fast == 0 {
        check(sleep(45) == 0);
        exit(4321);
    }

    let mut code: i32 = 0;
    let one = wait(&mut code as *mut i32);
    check(one > 0);
    let first_code = code;
    let two = wait(&mut code as *mut i32);
    check(two > 0);
    let second_code = code;
    check(one != two);
    check(
        (first_code == 1234 && second_code == 4321) || (first_code == 4321 && second_code == 1234),
    );
}

/// Empty-string prints take the kernel print sleep lock without producing
/// output, so the contended acquire path is exercised without flooding UART.
fn lock_probes(iterations: usize) {
    for _ in 0..iterations {
        check(print(b"\0") == 0);
    }
}

/// Two children print concurrently. The kernel serializes printing with a
/// sleep lock, so the contended acquire path is actually exercised.
fn sleeplock_phase() {
    let first = fork();
    check(first >= 0);
    if first == 0 {
        check(sleep(2) == 0);
        print(b"lab-6 sleeplock writer A\n\0");
        lock_probes(100_000);
        print(b"lab-6 sleeplock writer A finished\n\0");
        exit(1234);
    }

    let second = fork();
    check(second >= 0);
    if second == 0 {
        check(sleep(2) == 0);
        print(b"lab-6 sleeplock writer B\n\0");
        lock_probes(100_000);
        print(b"lab-6 sleeplock writer B finished\n\0");
        exit(4321);
    }

    let mut code: i32 = 0;
    let one = wait(&mut code as *mut i32);
    check(one > 0);
    let first_code = code;
    let two = wait(&mut code as *mut i32);
    check(two > 0);
    let second_code = code;
    check(one != two);
    check(
        (first_code == 1234 && second_code == 4321) || (first_code == 4321 && second_code == 1234),
    );
}

/// A middle process exits before its child. The child is re-parented to the
/// root and remains reapable.
fn reparent_phase() {
    let middle = fork();
    check(middle >= 0);
    if middle == 0 {
        let grandchild = fork();
        check(grandchild >= 0);
        if grandchild == 0 {
            check(sleep(5) == 0);
            exit(99);
        }
        exit(7);
    }

    let mut code: i32 = 0;
    let reaped_middle = wait(&mut code as *mut i32);
    check(reaped_middle == middle);
    check(code == 7);

    let reaped_grandchild = wait(&mut code as *mut i32);
    check(reaped_grandchild > 0);
    check(reaped_grandchild != middle);
    check(code == 99);
}

#[unsafe(link_section = ".text.entry")]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let pid = getpid();
    check(pid == 1);
    print(b"proczero: hello world!\n\0");
    print_int(pid);
    print(b" is the root pid\n\0");

    // Data prepared before fork: one word on the stack, one on the brk heap and
    // one in an anonymous mmap region.
    let stack_marker: u64 = 0x5a5a_1234_5678_9abc;
    let marker_ptr = &stack_marker as *const u64;

    let heap_base = brk(0);
    check(heap_base > 0);
    let grown = brk(heap_base as usize + PAGE_SIZE);
    check(grown == heap_base + PAGE_SIZE as isize);
    let heap_page = ((heap_base as usize) + PAGE_SIZE - 1) & !(PAGE_SIZE - 1);
    let heap_word = heap_page as *mut u64;
    unsafe {
        heap_word.write_volatile(0xdead_beef_cafe_babe);
    }

    let mapped = mmap(0, PAGE_SIZE);
    check(mapped > 0);
    let mapped_word = mapped as *mut u64;
    unsafe {
        mapped_word.write_volatile(0xfeed_face_0bad_f00d);
    }

    four_flows(marker_ptr, heap_word, mapped_word);
    sleep_phase();
    sleeplock_phase();
    reparent_phase();

    print(b"lab-6 user: done\n\0");

    // The root must stay alive so orphaned children still have a parent.
    loop {
        let _ = sleep(1000);
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo<'_>) -> ! {
    check(false);
    loop {
        core::hint::spin_loop();
    }
}
