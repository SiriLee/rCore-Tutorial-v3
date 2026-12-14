//! Fixed-capacity process table and process lifecycle.
//!
//! Slots are stable indices; no movable Rust reference to a process is kept in
//! a static. Every state transition that another hart can observe happens under
//! `TABLE_LOCK`.

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::process::UserProcess;
use crate::scheduler;
use crate::sync::{SpinLock, SpinLockGuard};
use crate::task_context::TaskContext;
use crate::test_state;
use crate::trap_user::UserTrapContext;

pub const NPROC: usize = 32;
pub const NCPU: usize = 2;
pub const KERNEL_STACK_SIZE: usize = 128 * 1024;

#[derive(Copy, Clone, Eq, PartialEq)]
pub enum ProcessState {
    Unused,
    Embryo,
    Runnable,
    Running,
    SwitchingRunnable,
    SwitchingSleep,
    Sleeping,
    SwitchingZombie,
    Zombie,
    Reaping,
}

#[derive(Copy, Clone)]
pub struct ProcessSlot {
    pub pid: usize,
    pub state: ProcessState,
    pub parent: Option<usize>,
    pub exit_code: i32,
    pub sleep_channel: Option<usize>,
    pub wake_pending: bool,
}

impl ProcessSlot {
    const fn unused() -> Self {
        Self {
            pid: 0,
            state: ProcessState::Unused,
            parent: None,
            exit_code: 0,
            sleep_channel: None,
            wake_pending: false,
        }
    }
}

/// 32 process kernel stacks. Each stack is page aligned and independent, so a
/// process can keep a deep syscall frame across a context switch.
#[allow(dead_code)]
#[repr(align(4096))]
struct KernelStack([u8; KERNEL_STACK_SIZE]);

static mut KERNEL_STACKS: [KernelStack; NPROC] =
    [const { KernelStack([0; KERNEL_STACK_SIZE]) }; NPROC];

static TABLE_LOCK: SpinLock = SpinLock::new();
static NEXT_PID: AtomicUsize = AtomicUsize::new(1);
static mut SLOTS: [ProcessSlot; NPROC] = [const { ProcessSlot::unused() }; NPROC];
static mut PROCESSES: [Option<UserProcess>; NPROC] = [const { None }; NPROC];
static mut TASK_CONTEXTS: [TaskContext; NPROC] = [const { TaskContext::zero() }; NPROC];
static ROOT_SLOT: AtomicUsize = AtomicUsize::new(usize::MAX);

// Process-table self-test barriers.
static TEST_READY: AtomicBool = AtomicBool::new(false);
static TEST_ALLOCATED: AtomicUsize = AtomicUsize::new(0);
static TEST_FREED: AtomicUsize = AtomicUsize::new(0);
static TEST_TAKEN: [AtomicBool; NPROC] = [const { AtomicBool::new(false) }; NPROC];
static TEST_PIDS: [AtomicUsize; NPROC] = [const { AtomicUsize::new(0) }; NPROC];

fn slots_ptr() -> *mut ProcessSlot {
    // Safety: the pointer is only dereferenced while TABLE_LOCK is held or for
    // a slot that belongs exclusively to the current hart.
    core::ptr::addr_of_mut!(SLOTS) as *mut ProcessSlot
}

fn slot_ptr(slot: usize) -> *mut ProcessSlot {
    debug_assert!(slot < NPROC);
    unsafe { slots_ptr().add(slot) }
}

fn slot_ref(slot: usize) -> &'static mut ProcessSlot {
    unsafe { &mut *slot_ptr(slot) }
}

fn processes_ptr() -> *mut Option<UserProcess> {
    core::ptr::addr_of_mut!(PROCESSES) as *mut Option<UserProcess>
}

fn process_ptr(slot: usize) -> *mut Option<UserProcess> {
    debug_assert!(slot < NPROC);
    unsafe { processes_ptr().add(slot) }
}

fn task_contexts_ptr() -> *mut TaskContext {
    core::ptr::addr_of_mut!(TASK_CONTEXTS) as *mut TaskContext
}

pub fn task_context_ptr(slot: usize) -> *mut TaskContext {
    debug_assert!(slot < NPROC);
    unsafe { task_contexts_ptr().add(slot) }
}

fn reset_slot(slot: usize) {
    *slot_ref(slot) = ProcessSlot::unused();
}

/// Initialize the table and the PID allocator. Called by hart 0 only.
pub fn init() {
    let _guard = TABLE_LOCK.lock();
    for slot in 0..NPROC {
        reset_slot(slot);
    }
    NEXT_PID.store(1, Ordering::Release);
    ROOT_SLOT.store(usize::MAX, Ordering::Release);
}

pub fn set_root(slot: usize) {
    ROOT_SLOT.store(slot, Ordering::Release);
}

pub fn root_slot() -> Option<usize> {
    let slot = ROOT_SLOT.load(Ordering::Acquire);
    if slot < NPROC {
        Some(slot)
    } else {
        None
    }
}

pub fn kernel_stack_top(slot: usize) -> usize {
    assert!(slot < NPROC, "kernel stack slot out of range");
    let base =
        unsafe { (core::ptr::addr_of_mut!(KERNEL_STACKS) as *mut KernelStack).add(slot) as usize };
    let top = base + KERNEL_STACK_SIZE;
    assert_eq!(top & 0xf, 0, "kernel stack top must be 16-byte aligned");
    top
}

pub fn lock() -> SpinLockGuard<'static> {
    TABLE_LOCK.lock()
}

pub fn process_ref(slot: usize) -> &'static UserProcess {
    unsafe {
        (*process_ptr(slot))
            .as_ref()
            .expect("process slot has no address space")
    }
}

pub fn process_mut(slot: usize) -> &'static mut UserProcess {
    unsafe {
        (*process_ptr(slot))
            .as_mut()
            .expect("process slot has no address space")
    }
}

pub fn trap_context_ptr(slot: usize) -> *mut UserTrapContext {
    process_ref(slot).trap_cx_pa() as *mut UserTrapContext
}

pub fn pid_of(slot: usize) -> usize {
    slot_ref(slot).pid
}

pub fn state_locked(slot: usize) -> ProcessState {
    slot_ref(slot).state
}

pub fn set_state_locked(slot: usize, state: ProcessState) {
    slot_ref(slot).state = state;
}

/// Allocate one slot and assign a unique non-zero PID. The slot stays in
/// `Embryo` until `publish` makes it runnable.
pub fn alloc() -> Result<usize, &'static str> {
    let _guard = TABLE_LOCK.lock();
    let slot = (0..NPROC)
        .find(|slot| slot_ref(*slot).state == ProcessState::Unused)
        .ok_or("process table is full")?;
    let pid = NEXT_PID.fetch_add(1, Ordering::AcqRel);
    debug_assert!(pid != 0);
    let record = slot_ref(slot);
    *record = ProcessSlot {
        pid,
        state: ProcessState::Embryo,
        parent: None,
        exit_code: 0,
        sleep_channel: None,
        wake_pending: false,
    };
    Ok(slot)
}

pub fn publish(slot: usize, process: UserProcess, parent: Option<usize>) {
    unsafe {
        *process_ptr(slot) = Some(process);
    }
    unsafe {
        (*task_context_ptr(slot)).goto_trap_return(kernel_stack_top(slot));
    }
    let _guard = TABLE_LOCK.lock();
    let record = slot_ref(slot);
    record.parent = parent;
    record.wake_pending = false;
    record.sleep_channel = None;
    record.state = ProcessState::Runnable;
}

/// Reap a Zombie or discard an unpublished slot. The address space is dropped
/// without the table lock held.
pub fn free(slot: usize) -> Result<(), &'static str> {
    if slot >= NPROC {
        return Err("process slot out of range");
    }
    let had_process = {
        let _guard = TABLE_LOCK.lock();
        let state = slot_ref(slot).state;
        match state {
            ProcessState::Zombie => {
                slot_ref(slot).state = ProcessState::Reaping;
                true
            }
            ProcessState::Embryo | ProcessState::Unused => {
                reset_slot(slot);
                true
            }
            _ => return Err("process is not reapable"),
        }
    };
    if had_process {
        let process = unsafe { (*process_ptr(slot)).take() };
        drop(process);
    }
    let _guard = TABLE_LOCK.lock();
    reset_slot(slot);
    Ok(())
}

pub fn finish_switch(slot: usize) {
    let _guard = TABLE_LOCK.lock();
    let record = slot_ref(slot);
    match record.state {
        ProcessState::SwitchingRunnable => record.state = ProcessState::Runnable,
        ProcessState::SwitchingSleep => {
            if record.wake_pending {
                record.wake_pending = false;
                record.sleep_channel = None;
                record.state = ProcessState::Runnable;
            } else {
                record.state = ProcessState::Sleeping;
            }
        }
        ProcessState::SwitchingZombie => record.state = ProcessState::Zombie,
        _ => {}
    }
}

fn wake_slot_locked(slot: usize) -> bool {
    let record = slot_ref(slot);
    match record.state {
        ProcessState::Sleeping => {
            record.state = ProcessState::Runnable;
            record.sleep_channel = None;
            record.wake_pending = false;
            true
        }
        ProcessState::SwitchingSleep => {
            record.wake_pending = true;
            true
        }
        _ => false,
    }
}

pub fn wakeup(channel: usize) {
    let _guard = TABLE_LOCK.lock();
    for slot in 0..NPROC {
        let record = slot_ref(slot);
        if record.sleep_channel == Some(channel) {
            wake_slot_locked(slot);
        }
    }
}

pub fn sleep(channel: usize) {
    let Some(slot) = scheduler::current_slot() else {
        return;
    };
    let guard = TABLE_LOCK.lock();
    let record = slot_ref(slot);
    record.sleep_channel = Some(channel);
    record.wake_pending = false;
    record.state = ProcessState::SwitchingSleep;
    drop(guard);
    scheduler::sched();
}

/// Sleep while releasing an external condition lock under the table lock, so a
/// wakeup that races with the sleep can never be lost.
pub fn sleep_guarded(channel: usize, guard: SpinLockGuard<'_>) {
    let Some(slot) = scheduler::current_slot() else {
        drop(guard);
        return;
    };
    let table = TABLE_LOCK.lock();
    let record = slot_ref(slot);
    record.sleep_channel = Some(channel);
    record.wake_pending = false;
    record.state = ProcessState::SwitchingSleep;
    drop(guard);
    drop(table);
    scheduler::sched();
}

pub fn sleep_ticks(requested: usize) {
    if requested == 0 {
        return;
    }
    let start = crate::timer::ticks();
    let Some(deadline) = start.checked_add(requested) else {
        return;
    };
    while crate::timer::ticks() < deadline {
        sleep(crate::timer::ticks_channel());
    }
    let elapsed = crate::timer::ticks().saturating_sub(start);
    if elapsed >= requested {
        test_state::note_timer_sleep(scheduler::current_slot());
    }
}

pub fn current_pid() -> usize {
    scheduler::current_slot().map(pid_of).unwrap_or(0)
}

/// Fork the current process: allocate a child slot, deep-copy the address
/// space, rewrite the child trap context and publish it as Runnable.
pub fn fork_current(parent_context: &UserTrapContext) -> Result<usize, &'static str> {
    let parent_slot = scheduler::current_slot().ok_or("fork: no current process")?;
    let child_slot = alloc()?;

    let result = (|| -> Result<usize, &'static str> {
        let (child, verified) =
            process_ref(parent_slot).clone_for_fork(child_slot, parent_context)?;
        let pid = {
            let _guard = TABLE_LOCK.lock();
            slot_ref(child_slot).pid
        };
        if verified {
            test_state::pass_fork();
        } else {
            println!("lab-6 fork: child address space is not isolated");
        }
        publish(child_slot, child, Some(parent_slot));
        Ok(pid)
    })();

    if result.is_err() {
        let _ = free(child_slot);
        return result;
    }

    result
}

pub fn exit_current(code: i32) -> ! {
    let Some(slot) = scheduler::current_slot() else {
        loop {
            crate::arch::wait_for_interrupt();
        }
    };
    if root_slot() == Some(slot) {
        println!("lab-6 exit: the root process must not exit");
        loop {
            crate::arch::wait_for_interrupt();
        }
    }

    let root = root_slot();
    let parent;
    {
        let guard = TABLE_LOCK.lock();
        // Re-parent every direct child to the root process and wake sleepers so
        // they can observe the missing parent.
        for child in 0..NPROC {
            if child == slot {
                continue;
            }
            let record = slot_ref(child);
            if record.parent == Some(slot) {
                record.parent = root;
                wake_slot_locked(child);
            }
        }
        let record = slot_ref(slot);
        record.exit_code = code;
        record.sleep_channel = None;
        record.wake_pending = false;
        parent = record.parent;
        record.state = ProcessState::SwitchingZombie;
        if let Some(parent) = parent {
            wake_slot_locked(parent);
        }
        drop(guard);
    }

    scheduler::sched();
    // A Zombie is never scheduled again, so this context never resumes.
    loop {
        crate::arch::wait_for_interrupt();
    }
}

/// Wait for one Zombie child. The exit status is copied only after a successful
/// copyout; free happens only after the status reached user memory.
pub fn wait_current(exit_code_addr: usize) -> isize {
    let Some(slot) = scheduler::current_slot() else {
        return -1;
    };

    loop {
        let guard = TABLE_LOCK.lock();
        let mut zombie = None;
        let mut has_child = false;
        for child in 0..NPROC {
            let record = slot_ref(child);
            if record.parent != Some(slot) {
                continue;
            }
            has_child = true;
            if record.state == ProcessState::Zombie {
                zombie = Some((child, record.pid, record.exit_code));
                break;
            }
        }

        if let Some((child, pid, code)) = zombie {
            drop(guard);
            if exit_code_addr != 0 {
                let bytes = code.to_le_bytes();
                if crate::process::copy_to_user(exit_code_addr, &bytes).is_err() {
                    return -1;
                }
            }
            if free(child).is_err() {
                return -1;
            }
            if code == 1234 {
                test_state::pass_wait_exit();
            }
            return pid as isize;
        }

        if !has_child {
            drop(guard);
            return -1;
        }

        // The condition is the process table itself: sleep while holding the
        // table lock so a child exit cannot slip between scan and switch.
        let record = slot_ref(slot);
        record.sleep_channel = Some(slot);
        record.wake_pending = false;
        record.state = ProcessState::SwitchingSleep;
        drop(guard);
        scheduler::sched();
    }
}

/// Both harts allocate half the table, check uniqueness, release everything and
/// prove a slot can be reused.
pub fn concurrency_test(hart: usize) -> bool {
    debug_assert!(hart < NCPU);
    if hart == 0 {
        init();
        TEST_READY.store(true, Ordering::Release);
    } else {
        while !TEST_READY.load(Ordering::Acquire) {
            core::hint::spin_loop();
        }
    }

    let half = NPROC / NCPU;
    let mut mine = [usize::MAX; NPROC / NCPU];
    let mut ok = true;
    for index in 0..half {
        match alloc() {
            Ok(slot) => {
                if TEST_TAKEN[slot].swap(true, Ordering::AcqRel) {
                    println!("lab-6 process-table: slot {} was allocated twice", slot);
                    ok = false;
                }
                TEST_PIDS[slot].store(pid_of(slot), Ordering::Release);
                mine[index] = slot;
            }
            Err(_) => {
                println!("lab-6 process-table: allocation {} failed early", index);
                ok = false;
                break;
            }
        }
    }

    TEST_ALLOCATED.fetch_add(1, Ordering::AcqRel);
    while TEST_ALLOCATED.load(Ordering::Acquire) != NCPU {
        core::hint::spin_loop();
    }

    if hart == 0 {
        let mut seen_pid = [false; NPROC + 1];
        for slot in 0..NPROC {
            if !TEST_TAKEN[slot].load(Ordering::Acquire) {
                println!("lab-6 process-table: slot {} was never allocated", slot);
                ok = false;
                continue;
            }
            let pid = TEST_PIDS[slot].load(Ordering::Acquire);
            if pid == 0 || pid > NPROC || seen_pid[pid] {
                println!("lab-6 process-table: invalid PID {} on slot {}", pid, slot);
                ok = false;
            } else {
                seen_pid[pid] = true;
            }
        }
        if alloc().is_ok() {
            println!("lab-6 process-table: the 33rd allocation unexpectedly succeeded");
            ok = false;
        }
    }

    TEST_ALLOCATED.fetch_add(1, Ordering::AcqRel);
    while TEST_ALLOCATED.load(Ordering::Acquire) != 2 * NCPU {
        core::hint::spin_loop();
    }

    for slot in mine.into_iter().take(half) {
        if slot < NPROC && free(slot).is_err() {
            ok = false;
        }
    }

    TEST_FREED.fetch_add(1, Ordering::AcqRel);
    while TEST_FREED.load(Ordering::Acquire) != NCPU {
        core::hint::spin_loop();
    }

    let mut result = ok;
    if hart == 0 {
        match alloc() {
            Ok(slot) => {
                if slot >= NPROC || pid_of(slot) == 0 {
                    result = false;
                }
                let _ = free(slot);
            }
            Err(_) => result = false,
        }
        // Restore PID 1 for the root process; both harts are done with the
        // self-test at this barrier.
        init();
        test_state::report_process_table(result);
    }

    result
}
