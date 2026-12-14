//! Sleep lock: a mutex whose waiters sleep on the lock's own stable address.
//!
//! The short-lived internal spin lock protects `locked`/`owner_pid` only. When
//! acquisition fails the waiter registers the channel under the process-table
//! lock while releasing the internal lock, so a release cannot be lost.

use core::cell::UnsafeCell;

use crate::process_table;
use crate::sync::SpinLock;
use crate::test_state;

struct SleepLockState {
    locked: bool,
    owner_pid: usize,
}

pub struct SleepLock {
    guard: SpinLock,
    state: UnsafeCell<SleepLockState>,
}

unsafe impl Sync for SleepLock {}

impl SleepLock {
    pub const fn new() -> Self {
        Self {
            guard: SpinLock::new(),
            state: UnsafeCell::new(SleepLockState {
                locked: false,
                owner_pid: 0,
            }),
        }
    }

    fn channel(&self) -> usize {
        self as *const Self as usize
    }

    pub fn acquire(&self) {
        loop {
            let guard = self.guard.lock();
            {
                // Safety: the internal spin lock is held for this borrow.
                let state = unsafe { &mut *self.state.get() };
                if !state.locked {
                    state.locked = true;
                    state.owner_pid = process_table::current_pid();
                    drop(guard);
                    test_state::sleeplock_enter();
                    return;
                }
            }
            test_state::sleeplock_wait();
            process_table::sleep_guarded(self.channel(), guard);
        }
    }

    pub fn release(&self) {
        let pid = process_table::current_pid();
        {
            let guard = self.guard.lock();
            // Safety: the internal spin lock is held for this borrow.
            let state = unsafe { &mut *self.state.get() };
            if !state.locked || state.owner_pid != pid {
                let owner = state.owner_pid;
                drop(guard);
                println!(
                    "lab-6 sleeplock: release by pid {} but owner is {}",
                    pid, owner
                );
                return;
            }
            state.locked = false;
            state.owner_pid = 0;
        }
        test_state::sleeplock_leave();
        process_table::wakeup(self.channel());
    }

    #[allow(dead_code)]
    pub fn holding(&self) -> bool {
        let _guard = self.guard.lock();
        // Safety: the internal spin lock is held for this borrow.
        let state = unsafe { &*self.state.get() };
        state.locked && state.owner_pid == process_table::current_pid()
    }
}
