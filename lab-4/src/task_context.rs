/// Kernel-side context used only by `__switch`.
///
/// The layout must match `switch.S`: `ra`, `sp`, then `s0..s11`.
#[repr(C)]
pub struct TaskContext {
    pub ra: usize,
    pub sp: usize,
    pub s: [usize; 12],
}

const _: () = assert!(
    core::mem::size_of::<TaskContext>() == 14 * core::mem::size_of::<usize>(),
    "TaskContext must hold ra, sp and 12 callee-saved registers"
);
const _: () = assert!(core::mem::offset_of!(TaskContext, ra) == 0);
const _: () = assert!(core::mem::offset_of!(TaskContext, sp) == 8);
const _: () = assert!(core::mem::offset_of!(TaskContext, s) == 16);

impl TaskContext {
    pub const fn zero() -> Self {
        Self {
            ra: 0,
            sp: 0,
            s: [0; 12],
        }
    }

    /// Make `__switch` resume at `trap_return` with the process kernel stack.
    pub fn goto_trap_return(&mut self, kernel_sp: usize) {
        self.ra = crate::trap_user::trap_return as *const () as usize;
        self.sp = kernel_sp;
        self.s = [0; 12];
    }
}

unsafe extern "C" {
    fn __switch(current: *mut TaskContext, next: *mut TaskContext);
}

/// Switch from `current` to `next`; both pointers must stay valid.
///
/// # Safety
/// `current` and `next` must point to live, aligned `TaskContext` values. The
/// caller must not keep references to kernel state across the switch without
/// accounting for the new stack.
pub unsafe fn switch(current: &mut TaskContext, next: &mut TaskContext) {
    __switch(current, next);
}
