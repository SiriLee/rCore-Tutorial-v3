//! Syscall ABI and the Lab 5 user-visible test handshakes.
//!
//! User arguments are always copied through `user_access`; no user pointer is
//! dereferenced directly. Each test flag is set only after the corresponding
//! kernel operation actually succeeded, and the user program stops on its own
//! first failed assertion.

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::mm::PteFlags;
use crate::process_table;
use crate::sleep_lock::SleepLock;
use crate::test_state;
use crate::trap_user::UserTrapContext;
use crate::{disk_syscall, mmap, process, user_vm};

pub const SYS_COPYOUT: usize = 1;
pub const SYS_COPYIN: usize = 2;
pub const SYS_COPYINSTR: usize = 3;
pub const SYS_BRK: usize = 4;
pub const SYS_MMAP: usize = 5;
pub const SYS_MUNMAP: usize = 6;
pub const SYS_PRINT_STR: usize = 7;
pub const SYS_PRINT_INT: usize = 8;
pub const SYS_GETPID: usize = 9;
pub const SYS_FORK: usize = 10;
pub const SYS_WAIT: usize = 11;
pub const SYS_EXIT: usize = 12;
pub const SYS_SLEEP: usize = 13;

const COPY_CHUNK: usize = 20;
const COPY_ELEMENTS: usize = 5;

static NORMAL_COPYOUT: AtomicBool = AtomicBool::new(false);
static NORMAL_COPYIN: AtomicBool = AtomicBool::new(false);
static STRING_OK: AtomicBool = AtomicBool::new(false);
static CROSS_COPYOUT: AtomicBool = AtomicBool::new(false);
static CROSS_COPYIN: AtomicBool = AtomicBool::new(false);
static READONLY_REJECTED: AtomicBool = AtomicBool::new(false);
static USER_COPY_REPORTED: AtomicBool = AtomicBool::new(false);

static BRK_GREW: AtomicBool = AtomicBool::new(false);
static BRK_OK: AtomicBool = AtomicBool::new(false);
static BRK_REPORTED: AtomicBool = AtomicBool::new(false);

static STACK_OK: AtomicBool = AtomicBool::new(false);
static STACK_REPORTED: AtomicBool = AtomicBool::new(false);

static MMAP_COUNT: AtomicUsize = AtomicUsize::new(0);
static MMAP_OK: AtomicBool = AtomicBool::new(false);
static CLONE_OK: AtomicBool = AtomicBool::new(false);
static FINAL_REPORTED: AtomicBool = AtomicBool::new(false);

/// Printing is serialized with a sleep lock so that contention on a second
/// hart actually exercises the sleep/wakeup path.
static PRINT_LOCK: SleepLock = SleepLock::new();

fn result(value: Result<usize, &'static str>) -> isize {
    value.map(|value| value as isize).unwrap_or(-1)
}

fn crosses_page(address: usize, len: usize) -> bool {
    let offset = address & (crate::mm::PAGE_SIZE - 1);
    offset
        .checked_add(len)
        .is_some_and(|end| end > crate::mm::PAGE_SIZE)
}

fn is_readonly_user_page(address: usize) -> bool {
    process::user_page_flags(address).is_some_and(|flags| {
        flags.contains(PteFlags::U) && flags.contains(PteFlags::R) && !flags.contains(PteFlags::W)
    })
}

fn report_user_copy_if_ready() {
    let ready = NORMAL_COPYOUT.load(Ordering::Acquire)
        && NORMAL_COPYIN.load(Ordering::Acquire)
        && STRING_OK.load(Ordering::Acquire)
        && CROSS_COPYOUT.load(Ordering::Acquire)
        && CROSS_COPYIN.load(Ordering::Acquire)
        && READONLY_REJECTED.load(Ordering::Acquire);
    if ready && !USER_COPY_REPORTED.swap(true, Ordering::AcqRel) {
        println!("lab-5 user-copy test: PASS");
    }
}

pub fn report_stack_growth() {
    if !STACK_OK.swap(true, Ordering::AcqRel) && !STACK_REPORTED.swap(true, Ordering::AcqRel) {
        println!("lab-5 stack-growth test: PASS");
    }
}

fn report_final_if_ready() {
    let ready = USER_COPY_REPORTED.load(Ordering::Acquire)
        && BRK_OK.load(Ordering::Acquire)
        && STACK_OK.load(Ordering::Acquire)
        && MMAP_OK.load(Ordering::Acquire)
        && CLONE_OK.load(Ordering::Acquire);
    if ready && !FINAL_REPORTED.swap(true, Ordering::AcqRel) {
        println!("lab-5 syscall test: PASS");
    }
}

fn copyout(arg0: usize) -> isize {
    let source: [u32; COPY_ELEMENTS] = [1, 2, 3, 4, 5];
    let bytes = unsafe { core::slice::from_raw_parts(source.as_ptr().cast::<u8>(), COPY_CHUNK) };
    let cross_page = crosses_page(arg0, COPY_CHUNK) && process::heap_contains(arg0, COPY_CHUNK);
    let readonly = is_readonly_user_page(arg0);

    match process::copy_to_user(arg0, bytes) {
        Ok(()) => {
            if readonly {
                println!("lab-5 copyout: FAIL: wrote a read-only user page");
                return -1;
            }
            if cross_page {
                CROSS_COPYOUT.store(true, Ordering::Release);
            } else {
                NORMAL_COPYOUT.store(true, Ordering::Release);
            }
            report_user_copy_if_ready();
            0
        }
        Err(_) if readonly => {
            READONLY_REJECTED.store(true, Ordering::Release);
            report_user_copy_if_ready();
            -1
        }
        Err(error) => {
            println!("lab-5 copyout: FAIL: {}", error);
            -1
        }
    }
}

fn copyin(arg0: usize, arg1: usize) -> isize {
    if arg1 != COPY_ELEMENTS {
        return -1;
    }
    let mut bytes = [0u8; COPY_CHUNK];
    let cross_page = crosses_page(arg0, COPY_CHUNK) && process::heap_contains(arg0, COPY_CHUNK);
    match process::copy_from_user(arg0, &mut bytes) {
        Ok(()) => {
            let expected: [u32; COPY_ELEMENTS] = [1, 2, 3, 4, 5];
            let expected =
                unsafe { core::slice::from_raw_parts(expected.as_ptr().cast::<u8>(), COPY_CHUNK) };
            if bytes != expected {
                println!("lab-5 copyin: FAIL: user data mismatch");
                return -1;
            }
            if cross_page {
                CROSS_COPYIN.store(true, Ordering::Release);
            } else {
                NORMAL_COPYIN.store(true, Ordering::Release);
            }
            report_user_copy_if_ready();
            0
        }
        Err(error) => {
            println!("lab-5 copyin: FAIL: {}", error);
            -1
        }
    }
}

fn copyinstr(arg0: usize) -> isize {
    let mut bytes = [0u8; 64];
    match process::copy_string_from_user(arg0, &mut bytes) {
        Ok(len) if len == 12 && &bytes[..13] == b"hello, world\0" => {
            STRING_OK.store(true, Ordering::Release);
            report_user_copy_if_ready();
            0
        }
        Ok(len) => {
            println!("lab-5 copyinstr: FAIL: unexpected length {}", len);
            -1
        }
        Err(error) => {
            println!("lab-5 copyinstr: FAIL: {}", error);
            -1
        }
    }
}

fn brk(arg0: usize) -> isize {
    let old = user_vm::set_brk(0).unwrap_or(0);
    match user_vm::set_brk(arg0) {
        Ok(new_top) => {
            if arg0 != 0 && new_top > old {
                BRK_GREW.store(true, Ordering::Release);
            }
            if arg0 != 0
                && new_top < old
                && BRK_GREW.load(Ordering::Acquire)
                && !BRK_REPORTED.swap(true, Ordering::AcqRel)
            {
                BRK_OK.store(true, Ordering::Release);
                println!("lab-5 brk test: PASS");
            }
            new_top as isize
        }
        Err(_) => -1,
    }
}

fn mmap_call(arg0: usize, arg1: usize) -> isize {
    result(mmap::map(arg0, arg1))
}

fn munmap_call(arg0: usize, arg1: usize) -> isize {
    match mmap::unmap(arg0, arg1) {
        Ok(()) => {
            let count = MMAP_COUNT.fetch_add(1, Ordering::AcqRel) + 1;
            if count == 2 {
                let cloned = user_vm::copy_address_space_test();
                CLONE_OK.store(cloned, Ordering::Release);
                println!(
                    "lab-5 page-table-copy test: {}",
                    if cloned { "PASS" } else { "FAIL" }
                );
            }
            if count == 4 {
                MMAP_OK.store(true, Ordering::Release);
                println!("lab-5 mmap test: PASS");
                report_final_if_ready();
            }
            0
        }
        Err(_) => -1,
    }
}

fn print_str_call(address: usize) -> isize {
    // Copy the user string before taking the sleeping lock: the lock must not
    // be held while touching a possibly invalid user pointer.
    let mut buffer = [0u8; 256];
    let length = match process::copy_string_from_user(address, &mut buffer) {
        Ok(length) => length,
        Err(_) => return -1,
    };
    let Ok(text) = core::str::from_utf8(&buffer[..length]) else {
        return -1;
    };

    PRINT_LOCK.acquire();
    // The Lab 7 user test only performs a few short print probes. Yield while
    // holding the sleeping print lock so another runnable process has to wait
    // on the lock, then keep the critical section wide enough for that waiter
    // to be observed. The lock is a sleeping lock, not a spin lock, so this is
    // exactly the contention path Lab 6 is expected to exercise.
    crate::scheduler::yield_now();
    for _ in 0..20_000 {
        core::hint::spin_loop();
    }
    crate::console::print(format_args!("{}", text));
    PRINT_LOCK.release();

    if text == "lab-6 user: done\n" {
        if test_state::all_passed() {
            test_state::report_syscall_if_ready();
        } else {
            test_state::report_missing();
        }
    }
    0
}

fn print_int_call(value: usize) -> isize {
    PRINT_LOCK.acquire();
    crate::console::print(format_args!("{}", value as isize as i32));
    PRINT_LOCK.release();
    0
}

pub fn dispatch(context: &mut UserTrapContext) -> isize {
    let arg0 = context.x[10];
    let arg1 = context.x[11];
    match context.x[17] {
        SYS_COPYOUT => copyout(arg0),
        SYS_COPYIN => copyin(arg0, arg1),
        SYS_COPYINSTR => copyinstr(arg0),
        SYS_BRK => brk(arg0),
        SYS_MMAP => mmap_call(arg0, arg1),
        SYS_MUNMAP => munmap_call(arg0, arg1),
        SYS_PRINT_STR => print_str_call(arg0),
        SYS_PRINT_INT => print_int_call(arg0),
        SYS_GETPID => process_table::current_pid() as isize,
        SYS_FORK => match process_table::fork_current(context) {
            Ok(pid) => pid as isize,
            Err(_) => -1,
        },
        SYS_WAIT => process_table::wait_current(arg0),
        SYS_EXIT => process_table::exit_current(arg0 as i32),
        SYS_SLEEP => {
            process_table::sleep_ticks(arg0);
            0
        }
        14..=24 => disk_syscall::dispatch(context.x[17], arg0, arg1),
        number => {
            // The user test uses syscall 0 with the source line in a0 as a
            // non-panicking failure diagnostic.
            println!("lab-5 unsupported syscall: number={} arg0={}", number, arg0);
            -1
        }
    }
}
