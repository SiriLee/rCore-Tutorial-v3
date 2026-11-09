#[repr(C)]
pub struct TaskContext {
    pub ra: usize,
    pub sp: usize,
    pub s: [usize; 12],
}

impl TaskContext {
    pub const fn zero() -> Self {
        Self { ra: 0, sp: 0, s: [0; 12] }
    }

    pub fn goto_trap_return(&mut self, kernel_sp: usize) {
        // TODO(task 5): 设置 ra=trap_return，sp=kernel_sp。
        let _ = kernel_sp;
    }
}

