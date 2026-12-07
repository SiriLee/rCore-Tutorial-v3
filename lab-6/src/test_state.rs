//! Lab 6 acceptance flags. Each PASS line is printed only after the kernel
//! observed the corresponding state transition, not when user code claims it.

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::scheduler::NCPU;

static PROCESS_TABLE_OK: AtomicBool = AtomicBool::new(false);
static SCHEDULER_OK: AtomicBool = AtomicBool::new(false);
static PREEMPTION_OK: AtomicBool = AtomicBool::new(false);
static FORK_OK: AtomicBool = AtomicBool::new(false);
static WAIT_EXIT_OK: AtomicBool = AtomicBool::new(false);
static SLEEP_OK: AtomicBool = AtomicBool::new(false);
static SLEEPLOCK_OK: AtomicBool = AtomicBool::new(false);
static SYSCALL_OK: AtomicBool = AtomicBool::new(false);

static PROCESS_TABLE_REPORTED: AtomicBool = AtomicBool::new(false);
static SCHEDULER_REPORTED: AtomicBool = AtomicBool::new(false);
static PREEMPTION_HARTS: [AtomicBool; NCPU] = [const { AtomicBool::new(false) }; NCPU];
static PREEMPTION_REPORTED: AtomicBool = AtomicBool::new(false);
static FORK_REPORTED: AtomicBool = AtomicBool::new(false);
static WAIT_EXIT_REPORTED: AtomicBool = AtomicBool::new(false);
static SLEEP_SLOTS: AtomicUsize = AtomicUsize::new(0);
static SLEEP_REPORTED: AtomicBool = AtomicBool::new(false);
static SLEEPLOCK_WAITS: AtomicUsize = AtomicUsize::new(0);
static SLEEPLOCK_ACTIVE: AtomicUsize = AtomicUsize::new(0);
static SLEEPLOCK_MAX: AtomicUsize = AtomicUsize::new(0);
static SLEEPLOCK_REPORTED: AtomicBool = AtomicBool::new(false);

pub fn report_process_table(passed: bool) {
    if passed {
        PROCESS_TABLE_OK.store(true, Ordering::Release);
        if !PROCESS_TABLE_REPORTED.swap(true, Ordering::AcqRel) {
            println!("lab-6 process-table test: PASS");
        }
    } else {
        println!("lab-6 process-table test: FAIL");
    }
}

pub fn report_scheduler_if_ready(
    harts: &[AtomicBool; NCPU],
    slots: &AtomicUsize,
    yields: &AtomicUsize,
) {
    let all_harts = harts.iter().all(|hart| hart.load(Ordering::Acquire));
    let slot_count = slots.load(Ordering::Acquire).count_ones();
    let yield_count = yields.load(Ordering::Acquire);
    if all_harts && slot_count >= 2 && yield_count >= 2 {
        SCHEDULER_OK.store(true, Ordering::Release);
        if !SCHEDULER_REPORTED.swap(true, Ordering::AcqRel) {
            println!("lab-6 scheduler test: PASS");
        }
    }
}

pub fn note_preemption(hart: usize) {
    if hart >= NCPU {
        return;
    }
    PREEMPTION_HARTS[hart].store(true, Ordering::Release);
    if PREEMPTION_HARTS
        .iter()
        .all(|hart| hart.load(Ordering::Acquire))
    {
        PREEMPTION_OK.store(true, Ordering::Release);
        if !PREEMPTION_REPORTED.swap(true, Ordering::AcqRel) {
            println!("lab-6 preemption test: PASS");
        }
    }
}

pub fn pass_fork() {
    FORK_OK.store(true, Ordering::Release);
    if !FORK_REPORTED.swap(true, Ordering::AcqRel) {
        println!("lab-6 fork test: PASS");
    }
}

pub fn pass_wait_exit() {
    WAIT_EXIT_OK.store(true, Ordering::Release);
    if !WAIT_EXIT_REPORTED.swap(true, Ordering::AcqRel) {
        println!("lab-6 wait-exit test: PASS");
    }
}

pub fn note_timer_sleep(slot: Option<usize>) {
    let Some(slot) = slot else {
        return;
    };
    if slot >= crate::process_table::NPROC {
        return;
    }
    SLEEP_SLOTS.fetch_or(1usize << slot, Ordering::AcqRel);
    if SLEEP_SLOTS.load(Ordering::Acquire).count_ones() >= 2 {
        SLEEP_OK.store(true, Ordering::Release);
        if !SLEEP_REPORTED.swap(true, Ordering::AcqRel) {
            println!("lab-6 sleep-wakeup test: PASS");
        }
    }
}

pub fn sleeplock_wait() {
    SLEEPLOCK_WAITS.fetch_add(1, Ordering::AcqRel);
}

pub fn sleeplock_enter() {
    let active = SLEEPLOCK_ACTIVE.fetch_add(1, Ordering::AcqRel) + 1;
    SLEEPLOCK_MAX.fetch_max(active, Ordering::AcqRel);
    if active > 1 {
        println!(
            "lab-6 sleeplock: {} processes entered the critical section",
            active
        );
    }
}

pub fn sleeplock_leave() {
    SLEEPLOCK_ACTIVE.fetch_sub(1, Ordering::AcqRel);
    let waits = SLEEPLOCK_WAITS.load(Ordering::Acquire);
    let max = SLEEPLOCK_MAX.load(Ordering::Acquire);
    if waits > 0 && max <= 1 {
        SLEEPLOCK_OK.store(true, Ordering::Release);
        if !SLEEPLOCK_REPORTED.swap(true, Ordering::AcqRel) {
            println!("lab-6 sleeplock test: PASS");
        }
    }
}

pub fn all_passed() -> bool {
    PROCESS_TABLE_OK.load(Ordering::Acquire)
        && SCHEDULER_OK.load(Ordering::Acquire)
        && PREEMPTION_OK.load(Ordering::Acquire)
        && FORK_OK.load(Ordering::Acquire)
        && WAIT_EXIT_OK.load(Ordering::Acquire)
        && SLEEP_OK.load(Ordering::Acquire)
        && SLEEPLOCK_OK.load(Ordering::Acquire)
}

pub fn report_syscall_if_ready() {
    if all_passed() && !SYSCALL_OK.swap(true, Ordering::AcqRel) {
        println!("lab-6 syscall test: PASS");
    }
}

pub fn report_missing() {
    println!(
        "lab-6 final: table={} sched={} preempt={} fork={} wait={} sleep={} sleeplock={}",
        PROCESS_TABLE_OK.load(Ordering::Acquire),
        SCHEDULER_OK.load(Ordering::Acquire),
        PREEMPTION_OK.load(Ordering::Acquire),
        FORK_OK.load(Ordering::Acquire),
        WAIT_EXIT_OK.load(Ordering::Acquire),
        SLEEP_OK.load(Ordering::Acquire),
        SLEEPLOCK_OK.load(Ordering::Acquire),
    );
}
