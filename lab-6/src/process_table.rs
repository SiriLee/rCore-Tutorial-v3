use crate::sync::{SpinLock, SpinLockGuard};

pub const NPROC: usize = 32;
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

pub struct ProcessSlot {
    pub pid: usize,
    pub state: ProcessState,
    pub parent: Option<usize>,
    pub exit_code: i32,
    pub sleep_channel: Option<usize>,
    pub wake_pending: bool,
}

static TABLE_LOCK: SpinLock = SpinLock::new();

pub fn init() {
    // TODO(task 2): 用 TABLE_LOCK 保护固定槽位数组；初始化 PID 和每槽内核栈。
    let _ = &TABLE_LOCK;
}

pub fn alloc() -> Result<usize, &'static str> {
    // TODO(task 2): 申请并锁定一个 Unused 槽位。
    Err("not implemented")
}

pub fn free(_slot: usize) -> Result<(), &'static str> {
    // TODO(task 2/6): 回收 Zombie 槽位拥有的全部资源。
    Err("not implemented")
}

pub fn fork_current() -> Result<usize, &'static str> {
    // TODO(task 5): 深复制当前进程并发布 Runnable 子进程。
    Err("not implemented")
}

pub fn exit_current(_code: i32) -> ! {
    // TODO(task 6): 再父化、保存退出码并切换为 Zombie。
    loop {
        core::hint::spin_loop();
    }
}

pub fn wait_current(_exit_code_addr: usize) -> isize {
    // TODO(task 6): 等待并回收当前进程的 Zombie 子进程。
    -1
}

pub fn sleep(_channel: usize) {
    // TODO(task 6): 原子登记睡眠通道并切回调度器。
}

pub fn sleep_guarded(_channel: usize, _guard: SpinLockGuard<'_>) {
    // TODO(task 6): 先取得表锁，再释放外部 guard，登记睡眠并切换。
}

pub fn wakeup(_channel: usize) {
    // TODO(task 6): 唤醒等待指定通道的全部进程。
}
