//! User virtual-memory operations: heap, automatic stack growth and address
//! space copying. All actual page-table mutation lives in `process` because
//! the current process owns the page table and the frame ownership table.

pub const MMAP_BEGIN: usize = 0x1000_0000;
pub const MMAP_END: usize = 0x2000_0000;
pub const MAX_STACK_PAGES: usize = 16;

pub fn set_brk(new_top: usize) -> Result<usize, &'static str> {
    crate::process::brk_current(new_top)
}

pub fn grow_stack(fault_addr: usize) -> Result<(), &'static str> {
    crate::process::grow_current_stack(fault_addr)
}

pub fn copy_address_space_test() -> bool {
    crate::process::test_current_deep_copy()
}
