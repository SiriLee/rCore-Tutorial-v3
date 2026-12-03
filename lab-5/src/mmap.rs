//! Fixed-capacity mmap region node pool.
//!
//! The pool is shared by both harts during startup and by the single user
//! process afterwards. A spin lock protects only the free list and the node
//! metadata; callers never allocate physical frames or touch a page table
//! while holding it.

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::sync::SpinLock;

pub const N_MMAP: usize = 256;
const NONE: usize = usize::MAX;
const HALF: usize = N_MMAP / 2;

#[derive(Copy, Clone)]
pub struct MmapRegion {
    pub start: usize,
    pub pages: usize,
    pub next: Option<usize>,
}

#[derive(Copy, Clone)]
struct Node {
    region: MmapRegion,
    next_free: Option<usize>,
    free: bool,
}

static POOL_LOCK: SpinLock = SpinLock::new();
static mut POOL: [Node; N_MMAP] = [Node {
    region: MmapRegion {
        start: 0,
        pages: 0,
        next: None,
    },
    next_free: None,
    free: false,
}; N_MMAP];
static FREE_HEAD: AtomicUsize = AtomicUsize::new(NONE);
static INITIALIZED: AtomicBool = AtomicBool::new(false);
static POOL_READY: AtomicBool = AtomicBool::new(false);
static BARRIER_ONE: AtomicUsize = AtomicUsize::new(0);
static BARRIER_TWO: AtomicUsize = AtomicUsize::new(0);
static ALLOCATED: [AtomicUsize; N_MMAP] = [const { AtomicUsize::new(NONE) }; N_MMAP];

fn pool_node(index: usize) -> *mut Node {
    debug_assert!(index < N_MMAP);
    // Safety: the index is checked by every caller and POOL lives forever.
    unsafe { (core::ptr::addr_of_mut!(POOL) as *mut Node).add(index) }
}

/// Initialize the free list once. Safe to call from more than one hart.
pub fn init() {
    let _guard = POOL_LOCK.lock();
    if INITIALIZED.load(Ordering::Acquire) {
        return;
    }
    for index in 0..N_MMAP {
        // Safety: the pool lock is held and the index is in range.
        unsafe {
            *pool_node(index) = Node {
                region: MmapRegion {
                    start: 0,
                    pages: 0,
                    next: None,
                },
                next_free: if index + 1 < N_MMAP {
                    Some(index + 1)
                } else {
                    None
                },
                free: true,
            };
        }
    }
    FREE_HEAD.store(if N_MMAP == 0 { NONE } else { 0 }, Ordering::Relaxed);
    INITIALIZED.store(true, Ordering::Release);
}

fn alloc_locked() -> Option<usize> {
    let index = FREE_HEAD.load(Ordering::Relaxed);
    if index == NONE {
        return None;
    }
    // Safety: the pool lock is held and `index` came from the free list.
    let node = unsafe { &mut *pool_node(index) };
    if !node.free {
        return None;
    }
    FREE_HEAD.store(node.next_free.unwrap_or(NONE), Ordering::Relaxed);
    node.next_free = None;
    node.free = false;
    node.region = MmapRegion {
        start: 0,
        pages: 0,
        next: None,
    };
    Some(index)
}

fn alloc() -> Option<usize> {
    let _guard = POOL_LOCK.lock();
    alloc_locked()
}

fn free_locked(index: usize) -> Result<(), &'static str> {
    if index >= N_MMAP {
        return Err("invalid mmap node");
    }
    // Safety: the pool lock is held and the index is in range.
    let node = unsafe { &mut *pool_node(index) };
    if node.free {
        return Err("duplicate mmap node release");
    }
    node.free = true;
    node.region = MmapRegion {
        start: 0,
        pages: 0,
        next: None,
    };
    let old_head = FREE_HEAD.load(Ordering::Relaxed);
    node.next_free = if old_head == NONE {
        None
    } else {
        Some(old_head)
    };
    FREE_HEAD.store(index, Ordering::Relaxed);
    Ok(())
}

fn free(index: usize) -> Result<(), &'static str> {
    let _guard = POOL_LOCK.lock();
    free_locked(index)
}

fn free_count() -> usize {
    let _guard = POOL_LOCK.lock();
    let mut count = 0usize;
    for index in 0..N_MMAP {
        // Safety: the pool lock is held and the index is in range.
        if unsafe { (*pool_node(index)).free } {
            count += 1;
        }
    }
    count
}

pub fn pool_free_count() -> usize {
    free_count()
}

/// Two-hart safety test: each hart allocates half the nodes, both synchronize
/// at a barrier, release everything, then hart 0 verifies uniqueness and that
/// the free count returned to `N_MMAP`.
pub fn pool_hart_test(hart_id: usize) {
    if hart_id >= 2 {
        return;
    }
    if hart_id == 0 {
        init();
        POOL_READY.store(true, Ordering::Release);
    } else {
        while !POOL_READY.load(Ordering::Acquire) {
            core::hint::spin_loop();
        }
    }

    let begin = hart_id * HALF;
    let end = if hart_id == 0 { begin + HALF } else { N_MMAP };
    for slot in begin..end {
        let index = alloc().unwrap_or(NONE);
        ALLOCATED[slot].store(index, Ordering::Release);
    }

    BARRIER_ONE.fetch_add(1, Ordering::AcqRel);
    while BARRIER_ONE.load(Ordering::Acquire) != 2 {
        core::hint::spin_loop();
    }

    for slot in begin..end {
        let index = ALLOCATED[slot].load(Ordering::Acquire);
        if index != NONE {
            let _ = free(index);
        }
    }

    BARRIER_TWO.fetch_add(1, Ordering::AcqRel);
    while BARRIER_TWO.load(Ordering::Acquire) != 2 {
        core::hint::spin_loop();
    }

    if hart_id == 0 {
        let mut seen = [false; N_MMAP];
        let unique = ALLOCATED.iter().all(|slot| {
            let index = slot.load(Ordering::Acquire);
            if index >= N_MMAP || seen[index] {
                false
            } else {
                seen[index] = true;
                true
            }
        });
        let ok = unique && free_count() == N_MMAP;
        println!("lab-5 mmap-pool test: {}", if ok { "PASS" } else { "FAIL" });
    }
}

pub fn map(_begin: usize, _len: usize) -> Result<usize, &'static str> {
    // TODO(task 5): 选择区间、申请页面、有序插入并合并。
    Err("not implemented")
}

pub fn unmap(_begin: usize, _len: usize) -> Result<(), &'static str> {
    // TODO(task 5): 处理完整、前缀、后缀和中间取消映射。
    Err("not implemented")
}
