#![no_std]
#![no_main]

use core::{arch::asm, panic::PanicInfo};

const SYS_COPYOUT: usize = 1;
const SYS_COPYIN: usize = 2;
const SYS_COPYINSTR: usize = 3;
const SYS_BRK: usize = 4;
const SYS_MMAP: usize = 5;
const SYS_MUNMAP: usize = 6;

const PAGE_SIZE: usize = 4096;
const HELLO: &[u8] = b"hello, world\0";

#[inline(never)]
fn syscall(number: usize, arg0: usize, arg1: usize) -> isize {
    let mut result = arg0;
    unsafe {
        asm!(
            "ecall",
            inlateout("a0") result,
            in("a1") arg1,
            in("a7") number,
        );
    }
    result as isize
}

fn syscall1(number: usize, arg0: usize) -> isize {
    syscall(number, arg0, 0)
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

fn copy_tests() {
    let mut buffer = [0u32; 5];
    check(syscall(SYS_COPYOUT, buffer.as_mut_ptr() as usize, 0) == 0);
    check(buffer == [1, 2, 3, 4, 5]);
    check(syscall(SYS_COPYIN, buffer.as_ptr() as usize, 5) == 0);
    check(syscall1(SYS_COPYINSTR, HELLO.as_ptr() as usize) == 0);
}

fn brk_tests() {
    let base = syscall1(SYS_BRK, 0);
    check(base > 0);

    let grown = syscall1(SYS_BRK, base as usize + 9 * PAGE_SIZE);
    check(grown == base + (9 * PAGE_SIZE) as isize);
    let last = grown as usize - PAGE_SIZE;
    unsafe {
        (last as *mut u8).write_volatile(0x5a);
        check((last as *const u8).read_volatile() == 0x5a);
    }

    let shrunk = syscall1(SYS_BRK, base as usize + 4 * PAGE_SIZE);
    check(shrunk == base + (4 * PAGE_SIZE) as isize);

    // A 20-byte buffer that starts near the end of the first heap page and
    // crosses into the second one; both pages are still mapped after shrinking
    // to four pages.
    let first_heap_page = (base as usize + PAGE_SIZE - 1) & !(PAGE_SIZE - 1);
    let cross = first_heap_page + PAGE_SIZE - 10;
    check(syscall(SYS_COPYOUT, cross, 0) == 0);
    check(syscall(SYS_COPYIN, cross, 5) == 0);

    // The code page is user-readable but not writable.
    check(syscall(SYS_COPYOUT, 0x1000, 0) == -1);
}

#[inline(never)]
fn touch_deep_stack() {
    let sp: usize;
    unsafe {
        asm!("mv {}, sp", out(reg) sp);
    }
    let address = (sp - 4 * PAGE_SIZE) as *mut u8;
    unsafe {
        address.write_volatile(0x5a);
        check(address.read_volatile() == 0x5a);
    }
}

fn mmap_tests() {
    // Length rounds up to two pages; touch the second page to prove it exists.
    let preliminary = syscall(SYS_MMAP, 0, PAGE_SIZE + 1);
    check(preliminary > 0);
    let preliminary = preliminary as usize;
    check(preliminary % PAGE_SIZE == 0);
    unsafe {
        (preliminary as *mut u8).write_volatile(0x11);
        ((preliminary + PAGE_SIZE) as *mut u8).write_volatile(0x22);
        check((preliminary as *const u8).read_volatile() == 0x11);
        check(((preliminary + PAGE_SIZE) as *const u8).read_volatile() == 0x22);
    }
    check(syscall(SYS_MUNMAP, preliminary, 2 * PAGE_SIZE) == 0);

    let mapped = syscall(SYS_MMAP, 0, 3 * PAGE_SIZE);
    check(mapped > 0);
    let mapped = mapped as usize;
    check(mapped % PAGE_SIZE == 0);
    unsafe {
        (mapped as *mut u8).write_volatile(0x33);
        ((mapped + 2 * PAGE_SIZE) as *mut u8).write_volatile(0x44);
    }

    // Overlapping explicit mapping must fail while the range is live.
    check(syscall(SYS_MMAP, mapped, PAGE_SIZE) == -1);

    // Remove only the middle page; both outer pages stay usable.
    check(syscall(SYS_MUNMAP, mapped + PAGE_SIZE, PAGE_SIZE) == 0);
    unsafe {
        check((mapped as *const u8).read_volatile() == 0x33);
        check(((mapped + 2 * PAGE_SIZE) as *const u8).read_volatile() == 0x44);
    }
    check(syscall(SYS_MUNMAP, mapped, PAGE_SIZE) == 0);
    check(syscall(SYS_MUNMAP, mapped + 2 * PAGE_SIZE, PAGE_SIZE) == 0);

    // Releasing an unmapped range must fail without touching anything.
    check(syscall(SYS_MUNMAP, mapped, PAGE_SIZE) == -1);
}

#[unsafe(link_section = ".text.entry")]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    copy_tests();
    brk_tests();
    touch_deep_stack();
    mmap_tests();
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo<'_>) -> ! {
    check(false);
    loop {
        core::hint::spin_loop();
    }
}
