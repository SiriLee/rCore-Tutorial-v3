use crate::mm;

pub const TRAMPOLINE: usize = 0x7fff_f000;
pub const TRAP_CONTEXT: usize = TRAMPOLINE - mm::PAGE_SIZE;

pub struct UserProcess {
    // TODO(task 3-4): 保存页表、代码/栈/trap context/内核栈 FrameTracker。
    _marker: usize,
}

impl UserProcess {
    pub fn from_elf(_data: &[u8]) -> Result<Self, &'static str> {
        // TODO(task 3): 校验 ELF 并装载 PT_LOAD 段。
        Err("not implemented")
    }

    pub fn layout_check(&self) -> bool {
        // TODO(task 4): 检查代码、栈、guard、context 和 trampoline。
        let _ = self;
        false
    }
}

