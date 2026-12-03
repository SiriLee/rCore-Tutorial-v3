use crate::trap_user::UserTrapContext;

pub const SYS_COPYOUT: usize = 1;
pub const SYS_COPYIN: usize = 2;
pub const SYS_COPYINSTR: usize = 3;
pub const SYS_BRK: usize = 4;
pub const SYS_MMAP: usize = 5;
pub const SYS_MUNMAP: usize = 6;

pub fn dispatch(_context: &mut UserTrapContext) -> isize {
    // TODO(task 2-5): 从 a7/a0..a5 取编号和参数，调用对应实现。
    -1
}
