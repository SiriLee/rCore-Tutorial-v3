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

/// Ordered set of mapped regions. `start` and `pages` are page numbers.
pub struct RegionModel {
    head: Option<usize>,
}

impl RegionModel {
    pub const fn new() -> Self {
        Self { head: None }
    }

    fn region_at(index: usize) -> MmapRegion {
        // Safety: `index` is a live list index and the caller holds POOL_LOCK.
        unsafe { (*pool_node(index)).region }
    }

    fn region_end(region: MmapRegion) -> Result<usize, &'static str> {
        region
            .start
            .checked_add(region.pages)
            .ok_or("mmap: corrupted region")
    }

    pub fn check_free(&self, start: usize, pages: usize) -> Result<(), &'static str> {
        if pages == 0 {
            return Err("mmap: empty region");
        }
        let end = start.checked_add(pages).ok_or("mmap: range overflow")?;
        let _guard = POOL_LOCK.lock();
        let mut index = self.head;
        while let Some(current) = index {
            let region = Self::region_at(current);
            let region_end = Self::region_end(region)?;
            if end <= region.start {
                return Ok(());
            }
            if start < region_end {
                return Err("mmap: region overlap");
            }
            index = region.next;
        }
        Ok(())
    }

    pub fn check_contained(&self, start: usize, pages: usize) -> Result<(), &'static str> {
        if pages == 0 {
            return Err("munmap: empty region");
        }
        let end = start.checked_add(pages).ok_or("munmap: range overflow")?;
        let _guard = POOL_LOCK.lock();
        let mut index = self.head;
        while let Some(current) = index {
            let region = Self::region_at(current);
            let region_end = Self::region_end(region)?;
            if region.start <= start && end <= region_end {
                return Ok(());
            }
            if region.start >= start {
                break;
            }
            index = region.next;
        }
        Err("munmap: range is not mapped")
    }

    pub fn map(&mut self, start: usize, pages: usize) -> Result<(), &'static str> {
        if pages == 0 {
            return Err("mmap: empty region");
        }
        let end = start.checked_add(pages).ok_or("mmap: range overflow")?;
        let _guard = POOL_LOCK.lock();

        // Find the insertion point: previous < start <= next.
        let mut previous = None;
        let mut next = self.head;
        while let Some(current) = next {
            let region = Self::region_at(current);
            if region.start >= start {
                break;
            }
            previous = next;
            next = region.next;
        }

        let previous_end = match previous {
            Some(index) => Self::region_end(Self::region_at(index))?,
            None => 0,
        };
        if previous.is_some() && previous_end > start {
            return Err("mmap: region overlap");
        }
        let next_start = match next {
            Some(index) => Self::region_at(index).start,
            None => usize::MAX,
        };
        if end > next_start {
            return Err("mmap: region overlap");
        }

        let join_previous = previous.is_some() && previous_end == start;
        let join_next = next.is_some() && end == next_start;
        match (join_previous, join_next) {
            (true, true) => {
                let prev_index = previous.ok_or("mmap: missing predecessor")?;
                let next_index = next.ok_or("mmap: missing successor")?;
                let next_region = Self::region_at(next_index);
                let prev_region = unsafe { &mut (*pool_node(prev_index)).region };
                prev_region.pages = prev_region
                    .pages
                    .checked_add(pages)
                    .and_then(|value| value.checked_add(next_region.pages))
                    .ok_or("mmap: merged size overflow")?;
                prev_region.next = next_region.next;
                free_locked(next_index)?;
            }
            (true, false) => {
                let prev_index = previous.ok_or("mmap: missing predecessor")?;
                let prev_region = unsafe { &mut (*pool_node(prev_index)).region };
                prev_region.pages = prev_region
                    .pages
                    .checked_add(pages)
                    .ok_or("mmap: size overflow")?;
            }
            (false, true) => {
                let next_index = next.ok_or("mmap: missing successor")?;
                let next_region = unsafe { &mut (*pool_node(next_index)).region };
                next_region.start = start;
                next_region.pages = next_region
                    .pages
                    .checked_add(pages)
                    .ok_or("mmap: size overflow")?;
            }
            (false, false) => {
                let index = alloc_locked().ok_or("mmap: node pool exhausted")?;
                let node = unsafe { &mut *pool_node(index) };
                node.region = MmapRegion { start, pages, next };
                match previous {
                    Some(prev_index) => unsafe {
                        (*pool_node(prev_index)).region.next = Some(index);
                    },
                    None => self.head = Some(index),
                }
            }
        }
        Ok(())
    }

    pub fn unmap(&mut self, start: usize, pages: usize) -> Result<(), &'static str> {
        if pages == 0 {
            return Err("munmap: empty region");
        }
        let end = start.checked_add(pages).ok_or("munmap: range overflow")?;
        let _guard = POOL_LOCK.lock();

        let mut previous = None;
        let mut index = self.head;
        while let Some(current) = index {
            let region = Self::region_at(current);
            if Self::region_end(region)? > start {
                break;
            }
            previous = index;
            index = region.next;
        }

        let current = index.ok_or("munmap: range is not mapped")?;
        let region = Self::region_at(current);
        let region_end = Self::region_end(region)?;
        if region.start > start || end > region_end {
            return Err("munmap: range is not mapped");
        }

        match (start == region.start, end == region_end) {
            (true, true) => {
                match previous {
                    Some(prev_index) => unsafe {
                        (*pool_node(prev_index)).region.next = region.next;
                    },
                    None => self.head = region.next,
                }
                free_locked(current)?;
            }
            (true, false) => {
                let node = unsafe { &mut *pool_node(current) };
                node.region.start = end;
                node.region.pages = region_end - end;
            }
            (false, true) => {
                let node = unsafe { &mut *pool_node(current) };
                node.region.pages = start - region.start;
            }
            (false, false) => {
                // Allocate the right-hand node before touching any metadata;
                // pool exhaustion must leave the ordered list unchanged.
                let right = alloc_locked().ok_or("munmap: no node for split")?;
                let right_node = unsafe { &mut *pool_node(right) };
                right_node.region = MmapRegion {
                    start: end,
                    pages: region_end - end,
                    next: region.next,
                };
                let node = unsafe { &mut *pool_node(current) };
                node.region.next = Some(right);
                node.region.pages = start - region.start;
            }
        }
        Ok(())
    }

    pub fn first_fit(&self, pages: usize) -> Result<usize, &'static str> {
        if pages == 0 {
            return Err("mmap: empty region");
        }
        let mut candidate = crate::user_vm::MMAP_BEGIN / crate::mm::PAGE_SIZE;
        let limit = crate::user_vm::MMAP_END / crate::mm::PAGE_SIZE;
        let _guard = POOL_LOCK.lock();
        let mut index = self.head;
        while let Some(current) = index {
            let region = Self::region_at(current);
            let region_end = Self::region_end(region)?;
            if candidate
                .checked_add(pages)
                .is_some_and(|end| end <= region.start)
            {
                return Ok(candidate);
            }
            candidate = candidate.max(region_end);
            index = region.next;
        }
        if candidate.checked_add(pages).is_some_and(|end| end <= limit) {
            Ok(candidate)
        } else {
            Err("mmap: no free range")
        }
    }

    pub fn try_clone(&self) -> Result<Self, &'static str> {
        let mut result = Self::new();
        let mut index = self.head;
        while let Some(current) = index {
            let region = {
                let _guard = POOL_LOCK.lock();
                Self::region_at(current)
            };
            result.map(region.start, region.pages)?;
            index = region.next;
        }
        Ok(result)
    }

    pub fn regions_equal(&self, other: &Self) -> bool {
        let _guard = POOL_LOCK.lock();
        let mut left = self.head;
        let mut right = other.head;
        loop {
            match (left, right) {
                (None, None) => return true,
                (Some(a), Some(b)) => {
                    let left_region = Self::region_at(a);
                    let right_region = Self::region_at(b);
                    if left_region.start != right_region.start
                        || left_region.pages != right_region.pages
                    {
                        return false;
                    }
                    left = left_region.next;
                    right = right_region.next;
                }
                _ => return false,
            }
        }
    }
}

impl Drop for RegionModel {
    fn drop(&mut self) {
        let _guard = POOL_LOCK.lock();
        let mut index = self.head;
        while let Some(current) = index {
            let region = Self::region_at(current);
            index = region.next;
            free_locked(current).expect("mmap: duplicated region release");
        }
        self.head = None;
    }
}

pub fn map(begin: usize, len: usize) -> Result<usize, &'static str> {
    crate::process::mmap_current(begin, len)
}

pub fn unmap(begin: usize, len: usize) -> Result<(), &'static str> {
    crate::process::munmap_current(begin, len)
}
