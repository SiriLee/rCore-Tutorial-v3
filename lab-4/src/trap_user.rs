use crate::arch;

#[repr(C)]
pub struct UserTrapContext {
    pub x: [usize; 32],
    pub sstatus: usize,
    pub sepc: usize,
    pub kernel_satp: usize,
    pub kernel_sp: usize,
    pub trap_handler: usize,
}

pub fn layout_ok() -> bool {
    core::mem::size_of::<UserTrapContext>() == 37 * core::mem::size_of::<usize>()
}

pub fn init() {
    // TODO(task 6): 设置用户 trap 入口。
    let _ = arch::hart_id();
}

#[no_mangle]
extern "C" fn user_trap_handler(_context: &mut UserTrapContext) -> ! {
    // TODO(task 7): 分派 ecall、时钟和 UART。
    loop { arch::wait_for_interrupt(); }
}

