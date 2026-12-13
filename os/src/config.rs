#[allow(unused)]

pub const USER_STACK_SIZE: usize = 4096 * 2;
/// Gap between the end of the loaded image and the user stack.  It gives
/// Linux `brk` room to grow the heap before it meets the stack.
pub const USER_HEAP_GAP: usize = 0x10_0000;
pub const KERNEL_STACK_SIZE: usize = 4096 * 2;
pub const KERNEL_HEAP_SIZE: usize = 0x200_0000;
pub const PAGE_SIZE: usize = 0x1000;
pub const PAGE_SIZE_BITS: usize = 0xc;

pub const TRAMPOLINE: usize = usize::MAX - PAGE_SIZE + 1;
pub const TRAP_CONTEXT_BASE: usize = TRAMPOLINE - PAGE_SIZE;

pub use crate::board::{MEMORY_END, MMIO};
