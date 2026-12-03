pub const N_MMAP: usize = 256;

#[derive(Copy, Clone)]
pub struct MmapRegion {
    pub start: usize,
    pub pages: usize,
    pub next: Option<usize>,
}

pub fn init() {
    // TODO(task 4): 初始化固定节点仓库和空闲链表。
}

pub fn map(_begin: usize, _len: usize) -> Result<usize, &'static str> {
    // TODO(task 5): 选择区间、申请页面、有序插入并合并。
    Err("not implemented")
}

pub fn unmap(_begin: usize, _len: usize) -> Result<(), &'static str> {
    // TODO(task 5): 处理完整、前缀、后缀和中间取消映射。
    Err("not implemented")
}
