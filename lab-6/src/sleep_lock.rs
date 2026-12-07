use core::cell::UnsafeCell;

use crate::sync::SpinLock;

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

    pub fn acquire(&self) {
        // TODO(task 6): 竞争失败时按本锁地址睡眠，醒来后重新检查。
        let _ = &self.guard;
    }

    pub fn release(&self) {
        // TODO(task 6): 校验持有者，释放并唤醒本锁通道的等待者。
    }

    pub fn holding(&self) -> bool {
        // TODO(task 6): 在内部自旋锁保护下检查当前 PID。
        let _ = &self.state;
        false
    }
}
