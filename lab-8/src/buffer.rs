//! Fixed-size block buffer cache.
//!
//! The cache owns a small pool of 4 KiB data pages and maps each cached block
//! number to exactly one buffer node. Nodes with `refs > 0` are on the active
//! list and must never be reused; nodes with `refs == 0` are on the inactive
//! list and are recycled in least-recently-used order. A slot that is reused
//! for a different block always reloads the page from the device: a cached
//! copy is never treated as the new block's contents.

use crate::block::{BlockDevice, DiskError};
use crate::layout::BLOCK_SIZE;

pub const N_BUFFER: usize = 8;
pub const BLOCK_NUM_UNUSED: u32 = u32::MAX;

/// Sentinel index of the active list head. Buffer handles are `0..N_BUFFER`,
/// so the two list heads cannot collide with a real handle.
const ACTIVE_HEAD: usize = N_BUFFER;
const INACTIVE_HEAD: usize = N_BUFFER + 1;
const NODE_COUNT: usize = N_BUFFER + 2;

/// Opaque buffer index plus one, as returned to the kernel and user ABI.
pub type BufferHandle = usize;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BufferError {
    Disk(DiskError),
    NoBuffer,
    NoPage,
    InvalidHandle,
    NotHeld,
}

impl From<DiskError> for BufferError {
    fn from(value: DiskError) -> Self {
        Self::Disk(value)
    }
}

#[derive(Clone, Copy)]
struct BufferMeta {
    block_num: u32,
    refs: u32,
    page: Option<usize>,
    active: bool,
}

impl BufferMeta {
    const EMPTY: Self = Self {
        block_num: BLOCK_NUM_UNUSED,
        refs: 0,
        page: None,
        active: false,
    };
}

/// Data pages are kept separate from metadata so that a node can be reused
/// without copying the 4 KiB payload through the stack.
struct PagePool {
    pages: [[u8; BLOCK_SIZE]; N_BUFFER],
    used: [bool; N_BUFFER],
}

impl PagePool {
    const fn new() -> Self {
        Self {
            pages: [[0; BLOCK_SIZE]; N_BUFFER],
            used: [false; N_BUFFER],
        }
    }

    fn alloc(&mut self) -> Option<usize> {
        for slot in 0..N_BUFFER {
            if !self.used[slot] {
                self.used[slot] = true;
                self.pages[slot].fill(0);
                return Some(slot);
            }
        }
        None
    }

    fn free(&mut self, slot: usize) {
        self.pages[slot].fill(0);
        self.used[slot] = false;
    }
}

pub struct BufferCache<D: BlockDevice> {
    device: D,
    meta: [BufferMeta; N_BUFFER],
    next: [usize; NODE_COUNT],
    prev: [usize; NODE_COUNT],
    pages: PagePool,
    disk_reads: u32,
    disk_writes: u32,
}

impl<D: BlockDevice> BufferCache<D> {
    pub fn new(device: D) -> Self {
        let mut cache = Self {
            device,
            meta: [BufferMeta::EMPTY; N_BUFFER],
            next: [0; NODE_COUNT],
            prev: [0; NODE_COUNT],
            pages: PagePool::new(),
            disk_reads: 0,
            disk_writes: 0,
        };

        // Initially every node is inactive, oldest first. Active list empty.
        cache.next[ACTIVE_HEAD] = ACTIVE_HEAD;
        cache.prev[ACTIVE_HEAD] = ACTIVE_HEAD;
        cache.next[INACTIVE_HEAD] = 0;
        cache.prev[INACTIVE_HEAD] = N_BUFFER - 1;
        for node in 0..N_BUFFER {
            cache.prev[node] = if node == 0 { INACTIVE_HEAD } else { node - 1 };
            cache.next[node] = if node + 1 == N_BUFFER {
                INACTIVE_HEAD
            } else {
                node + 1
            };
        }
        cache
    }

    fn detach(&mut self, node: usize) {
        let prev = self.prev[node];
        let next = self.next[node];
        self.next[prev] = next;
        self.prev[next] = prev;
    }

    fn insert_after(&mut self, head: usize, node: usize) {
        let next = self.next[head];
        self.next[head] = node;
        self.prev[node] = head;
        self.next[node] = next;
        self.prev[next] = node;
    }

    fn insert_before(&mut self, head: usize, node: usize) {
        let prev = self.prev[head];
        self.next[prev] = node;
        self.prev[node] = prev;
        self.next[node] = head;
        self.prev[head] = node;
    }

    fn find(&self, head: usize, block_num: u32) -> Option<usize> {
        let mut node = self.next[head];
        while node != head {
            if self.meta[node].block_num == block_num {
                return Some(node);
            }
            node = self.next[node];
        }
        None
    }

    /// Attach a data page to `node` and load the current block number. The
    /// caller has already set `block_num`; a page that happens to remain from
    /// an older block must never be reused without a fresh device read.
    fn ensure_page_and_read(&mut self, node: usize) -> Result<(), BufferError> {
        if self.meta[node].page.is_some() {
            return Ok(());
        }
        let page = self.pages.alloc().ok_or(BufferError::NoPage)?;
        self.meta[node].page = Some(page);
        let block = self.meta[node].block_num;
        self.device.read_block(block, &mut self.pages.pages[page])?;
        self.disk_reads += 1;
        Ok(())
    }

    pub fn get(&mut self, block_num: u32) -> Result<BufferHandle, BufferError> {
        if let Some(node) = self.find(ACTIVE_HEAD, block_num) {
            self.meta[node].refs += 1;
            self.detach(node);
            self.insert_after(ACTIVE_HEAD, node);
            return Ok(node);
        }

        // An unreferenced buffer for this block is still a hit: reactivate the
        // existing page instead of issuing another device read.
        if let Some(node) = self.find(INACTIVE_HEAD, block_num) {
            self.detach(node);
            self.meta[node].active = true;
            self.meta[node].refs = 1;
            self.insert_after(ACTIVE_HEAD, node);
            self.ensure_page_and_read(node)?;
            return Ok(node);
        }

        // Evict the least recently used inactive node and reload it for the
        // requested block. The old payload must not survive the reuse.
        let node = self.prev[INACTIVE_HEAD];
        if node == INACTIVE_HEAD {
            return Err(BufferError::NoBuffer);
        }
        self.detach(node);
        self.meta[node].block_num = block_num;
        self.meta[node].active = true;
        self.meta[node].refs = 1;
        self.insert_before(ACTIVE_HEAD, node);
        if let Some(page) = self.meta[node].page {
            self.device
                .read_block(block_num, &mut self.pages.pages[page])?;
            self.disk_reads += 1;
        } else {
            self.ensure_page_and_read(node)?;
        }
        Ok(node)
    }

    pub fn put(&mut self, handle: BufferHandle) -> Result<(), BufferError> {
        self.validate_held(handle)?;
        self.meta[handle].refs -= 1;
        if self.meta[handle].refs == 0 {
            self.detach(handle);
            self.meta[handle].active = false;
            self.insert_after(INACTIVE_HEAD, handle);
        }
        Ok(())
    }

    pub fn data(&self, handle: BufferHandle) -> Result<&[u8; BLOCK_SIZE], BufferError> {
        self.validate_held(handle)?;
        let page = self.meta[handle].page.ok_or(BufferError::NoPage)?;
        Ok(&self.pages.pages[page])
    }

    pub fn data_mut(&mut self, handle: BufferHandle) -> Result<&mut [u8; BLOCK_SIZE], BufferError> {
        self.validate_held(handle)?;
        let page = self.meta[handle].page.ok_or(BufferError::NoPage)?;
        Ok(&mut self.pages.pages[page])
    }

    /// Explicit write-back. Only a held buffer can be written, so a stale
    /// inactive copy can never overwrite newer on-disk data accidentally.
    pub fn write(&mut self, handle: BufferHandle) -> Result<(), BufferError> {
        self.validate_held(handle)?;
        let page = self.meta[handle].page.ok_or(BufferError::NoPage)?;
        let block = self.meta[handle].block_num;
        self.device.write_block(block, &self.pages.pages[page])?;
        self.disk_writes += 1;
        Ok(())
    }

    /// Drop up to `count` data pages from the inactive list, oldest first.
    /// Reusing such a node later forces a device read for its block.
    pub fn flush_inactive_pages(&mut self, count: usize) -> usize {
        let mut freed = 0;
        let mut node = self.prev[INACTIVE_HEAD];
        while node != INACTIVE_HEAD && freed < count {
            let previous = self.prev[node];
            if let Some(page) = self.meta[node].page.take() {
                self.pages.free(page);
                freed += 1;
            }
            node = previous;
        }
        freed
    }

    pub fn block_num(&self, handle: BufferHandle) -> Result<u32, BufferError> {
        self.validate_held(handle)?;
        Ok(self.meta[handle].block_num)
    }

    pub fn refs(&self, handle: BufferHandle) -> Result<u32, BufferError> {
        if handle >= N_BUFFER {
            return Err(BufferError::InvalidHandle);
        }
        Ok(self.meta[handle].refs)
    }

    pub fn active_order(&self, out: &mut [u32; N_BUFFER]) -> usize {
        self.list_order(ACTIVE_HEAD, out)
    }

    pub fn inactive_order(&self, out: &mut [u32; N_BUFFER]) -> usize {
        self.list_order(INACTIVE_HEAD, out)
    }

    pub fn io_counts(&self) -> (u32, u32) {
        (self.disk_reads, self.disk_writes)
    }

    pub fn into_device(self) -> D {
        self.device
    }

    fn list_order(&self, head: usize, out: &mut [u32; N_BUFFER]) -> usize {
        let mut count = 0;
        let mut node = self.next[head];
        while node != head {
            out[count] = self.meta[node].block_num;
            count += 1;
            node = self.next[node];
        }
        count
    }

    fn validate_held(&self, handle: BufferHandle) -> Result<(), BufferError> {
        if handle >= N_BUFFER {
            return Err(BufferError::InvalidHandle);
        }
        if !self.meta[handle].active || self.meta[handle].refs == 0 {
            return Err(BufferError::NotHeld);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;
    use std::vec::Vec;

    struct MemoryDisk {
        blocks: Vec<[u8; BLOCK_SIZE]>,
    }

    impl MemoryDisk {
        fn new(count: usize) -> Self {
            Self {
                blocks: vec![[0; BLOCK_SIZE]; count],
            }
        }
    }

    impl BlockDevice for MemoryDisk {
        fn read_block(&mut self, block: u32, data: &mut [u8; BLOCK_SIZE]) -> Result<(), DiskError> {
            *data = *self
                .blocks
                .get(block as usize)
                .ok_or(DiskError::OutOfRange)?;
            Ok(())
        }

        fn write_block(&mut self, block: u32, data: &[u8; BLOCK_SIZE]) -> Result<(), DiskError> {
            *self
                .blocks
                .get_mut(block as usize)
                .ok_or(DiskError::OutOfRange)? = *data;
            Ok(())
        }
    }

    #[test]
    fn active_and_inactive_lists_follow_lru_rules() {
        let mut cache = BufferCache::new(MemoryDisk::new(32));
        let h1 = cache.get(10).unwrap();
        let h2 = cache.get(11).unwrap();
        let h3 = cache.get(12).unwrap();
        let mut order = [0; N_BUFFER];
        assert_eq!(cache.active_order(&mut order), 3);
        assert_eq!(&order[..3], &[10, 11, 12]);

        cache.put(h2).unwrap();
        cache.put(h1).unwrap();
        assert_eq!(cache.inactive_order(&mut order), 7);
        assert_eq!(&order[..2], &[10, 11]);

        // Reactivating an inactive buffer is a cache hit: no new disk read.
        let h2_again = cache.get(11).unwrap();
        assert_eq!(h2, h2_again);
        assert_eq!(cache.active_order(&mut order), 2);
        assert_eq!(&order[..2], &[11, 12]);
        assert_eq!(cache.io_counts().0, 3);
        cache.put(h2_again).unwrap();
        cache.put(h3).unwrap();
        assert_eq!(cache.flush_inactive_pages(3), 3);

        // A page-less inactive node must be reloaded on the next get.
        let h = cache.get(11).unwrap();
        assert_eq!(cache.io_counts().0, 4);
        cache.put(h).unwrap();
    }

    #[test]
    fn write_flush_and_read_round_trip_uses_device() {
        let mut cache = BufferCache::new(MemoryDisk::new(32));
        let handle = cache.get(7).unwrap();
        cache.data_mut(handle).unwrap()[..8].copy_from_slice(b"ABCDEFGH");
        cache.write(handle).unwrap();
        cache.put(handle).unwrap();
        assert_eq!(cache.flush_inactive_pages(N_BUFFER), 1);
        let handle = cache.get(7).unwrap();
        assert_eq!(&cache.data(handle).unwrap()[..8], b"ABCDEFGH");
        assert_eq!(cache.io_counts(), (2, 1));
    }

    #[test]
    fn reusing_a_buffer_loads_the_new_block() {
        let mut disk = MemoryDisk::new(N_BUFFER + 1);
        for (i, block) in disk.blocks.iter_mut().enumerate() {
            block[0] = i as u8;
        }
        let mut cache = BufferCache::new(disk);
        for block in 0..N_BUFFER as u32 {
            let handle = cache.get(block).unwrap();
            assert_eq!(cache.data(handle).unwrap()[0], block as u8);
            cache.put(handle).unwrap();
        }
        // All slots are inactive; evicting the oldest must read the new block.
        let handle = cache.get(N_BUFFER as u32).unwrap();
        assert_eq!(cache.data(handle).unwrap()[0], N_BUFFER as u8);
        cache.put(handle).unwrap();
    }

    #[test]
    fn referenced_buffers_are_not_evicted() {
        let mut cache = BufferCache::new(MemoryDisk::new(32));
        let pinned = cache.get(1).unwrap();
        for block in 2..=N_BUFFER as u32 + 1 {
            let handle = cache.get(block).unwrap();
            cache.put(handle).unwrap();
        }
        // The still-referenced block keeps its original identity and payload.
        assert_eq!(cache.block_num(pinned).unwrap(), 1);
        assert_eq!(cache.refs(pinned).unwrap(), 1);
        cache.put(pinned).unwrap();
        assert_eq!(cache.get(1).unwrap(), pinned);
    }

    #[test]
    fn invalid_and_released_handles_are_rejected() {
        let mut cache = BufferCache::new(MemoryDisk::new(32));
        assert_eq!(cache.put(N_BUFFER), Err(BufferError::InvalidHandle));
        let handle = cache.get(3).unwrap();
        cache.put(handle).unwrap();
        assert_eq!(cache.put(handle), Err(BufferError::NotHeld));
        assert_eq!(cache.data(handle), Err(BufferError::NotHeld));
    }
}
