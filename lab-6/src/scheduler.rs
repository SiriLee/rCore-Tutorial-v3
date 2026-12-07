pub const NCPU: usize = 2;

pub fn current_slot() -> Option<usize> {
    // TODO(task 3): 返回当前 hart 正在运行的进程槽位。
    None
}

pub fn scheduler() -> ! {
    // TODO(task 3): 循环扫描进程表并切换到 Runnable 进程。
    loop {
        core::hint::spin_loop();
    }
}

pub fn sched() {
    // TODO(task 3): 从当前进程切回本 hart 的调度器上下文。
}

pub fn yield_now() {
    // TODO(task 3): Running -> Runnable 后调用 sched。
}

pub fn on_user_timer() {
    // TODO(task 4): 完成 tick 处理后抢占当前用户进程。
}
