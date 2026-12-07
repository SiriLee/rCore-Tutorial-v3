//! Per-hart round-robin scheduler.
//!
//! A process is always resumed by the same hart that saved its kernel context:
//! slot parity is bound to a hart. This keeps per-hart `tp`, interrupt state and
//! scheduler context consistent without migrating live kernel stacks.

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::arch;
use crate::process_table::{self, ProcessState, NPROC};
use crate::task_context::{self, TaskContext};
use crate::test_state;

pub const NCPU: usize = 2;

static mut CURRENT: [Option<usize>; NCPU] = [const { None }; NCPU];
static mut CURSORS: [usize; NCPU] = [0; NCPU];
static mut SCHED_CONTEXTS: [TaskContext; NCPU] = [const { TaskContext::zero() }; NCPU];

static SCHEDULED_HARTS: [AtomicBool; NCPU] = [const { AtomicBool::new(false) }; NCPU];
static SCHEDULED_SLOTS: AtomicUsize = AtomicUsize::new(0);
static YIELD_COUNT: AtomicUsize = AtomicUsize::new(0);

fn current_ptr(hart: usize) -> *mut Option<usize> {
    debug_assert!(hart < NCPU);
    unsafe { (core::ptr::addr_of_mut!(CURRENT) as *mut Option<usize>).add(hart) }
}

fn cursor_ptr(hart: usize) -> *mut usize {
    debug_assert!(hart < NCPU);
    unsafe { (core::ptr::addr_of_mut!(CURSORS) as *mut usize).add(hart) }
}

pub fn scheduler_context_ptr(hart: usize) -> *mut TaskContext {
    debug_assert!(hart < NCPU);
    unsafe { (core::ptr::addr_of_mut!(SCHED_CONTEXTS) as *mut TaskContext).add(hart) }
}

pub fn current_slot() -> Option<usize> {
    let hart = arch::hart_id();
    if hart >= NCPU {
        return None;
    }
    unsafe { *current_ptr(hart) }
}

fn set_current(hart: usize, slot: Option<usize>) {
    unsafe {
        *current_ptr(hart) = slot;
    }
}

fn note_scheduled(hart: usize, slot: usize) {
    SCHEDULED_HARTS[hart].store(true, Ordering::Release);
    SCHEDULED_SLOTS.fetch_or(1usize << slot, Ordering::AcqRel);
    test_state::report_scheduler_if_ready(&SCHEDULED_HARTS, &SCHEDULED_SLOTS, &YIELD_COUNT);
}

fn note_yield() {
    YIELD_COUNT.fetch_add(1, Ordering::AcqRel);
    test_state::report_scheduler_if_ready(&SCHEDULED_HARTS, &SCHEDULED_SLOTS, &YIELD_COUNT);
}

/// Pick the next Runnable slot for this hart. The state change to `Running`
/// happens under the table lock, so a slot can never run on two harts.
fn pick_next(hart: usize) -> Option<usize> {
    let cursor = unsafe { *cursor_ptr(hart) };
    let mut next = cursor % NPROC;
    let mut picked = None;
    {
        let _guard = process_table::lock();
        for _ in 0..NPROC {
            let slot = next;
            next = (next + 1) % NPROC;
            if slot % NCPU != hart {
                continue;
            }
            if process_table::state_locked(slot) == ProcessState::Runnable {
                process_table::set_state_locked(slot, ProcessState::Running);
                picked = Some(slot);
                break;
            }
        }
    }
    unsafe {
        *cursor_ptr(hart) = next;
    }
    picked
}

pub fn scheduler() -> ! {
    let hart = arch::hart_id();
    assert!(hart < NCPU, "scheduler: hart id out of range");
    arch::disable_interrupts();

    loop {
        if let Some(slot) = pick_next(hart) {
            arch::disable_interrupts();
            set_current(hart, Some(slot));
            note_scheduled(hart, slot);
            let sched = scheduler_context_ptr(hart);
            let task = process_table::task_context_ptr(slot);
            unsafe {
                task_context::switch(&mut *sched, &mut *task);
            }
            process_table::finish_switch(slot);
            set_current(hart, None);
        } else {
            arch::enable_interrupts();
            arch::wait_for_interrupt();
            arch::disable_interrupts();
        }
    }
}

/// Switch from the current process back to this hart's scheduler context.
/// The caller has already moved `Running` to a `Switching*` state.
pub fn sched() {
    let hart = arch::hart_id();
    let Some(slot) = current_slot() else {
        panic!("sched: no current process");
    };
    arch::disable_interrupts();
    let sched = scheduler_context_ptr(hart);
    let task = process_table::task_context_ptr(slot);
    unsafe {
        // Save the process context and resume this hart's scheduler.
        task_context::switch(&mut *task, &mut *sched);
    }
}

pub fn yield_now() {
    let Some(slot) = current_slot() else {
        return;
    };
    {
        let _guard = process_table::lock();
        if process_table::state_locked(slot) != ProcessState::Running {
            return;
        }
        process_table::set_state_locked(slot, ProcessState::SwitchingRunnable);
    }
    note_yield();
    sched();
}

/// Called from the user timer trap after `timer::update`: the running user
/// process yields so other runnable slots can execute.
pub fn on_user_timer() {
    let hart = arch::hart_id();
    if current_slot().is_none() {
        return;
    }
    test_state::note_preemption(hart);
    yield_now();
}
