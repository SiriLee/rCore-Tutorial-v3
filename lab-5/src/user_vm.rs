pub const MMAP_BEGIN: usize = 0x1000_0000;
pub const MMAP_END: usize = 0x2000_0000;
pub const MAX_STACK_PAGES: usize = 16;

pub fn set_brk(_new_top: usize) -> Result<usize, &'static str> {
    // TODO(task 3): 查询、增长或缩小当前进程堆。
    Err("not implemented")
}

pub fn grow_stack(_fault_addr: usize) -> Result<(), &'static str> {
    // TODO(task 3): 验证 page fault 地址并向低地址扩展用户栈。
    Err("not implemented")
}

pub fn copy_address_space_test() -> bool {
    // TODO(task 6): 深复制、隔离检查、销毁和帧计数检查。
    false
}
