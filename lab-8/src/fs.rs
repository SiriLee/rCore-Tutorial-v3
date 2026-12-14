//! Minimal disk filesystem: superblock, inode bitmap and data bitmap.
//!
//! Only block and bitmap management lives here; inode contents, directories
//! and path resolution belong to Lab 8. All metadata blocks are reached
//! through the buffer cache, so reading or changing a bitmap also exercises
//! the shared cache path.

use crate::block::BlockDevice;
use crate::buffer::{BufferCache, BufferError, BufferHandle, N_BUFFER};
use crate::layout::{SuperBlock, BITS_PER_BLOCK, BLOCK_SIZE};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FsError {
    Buffer(BufferError),
    InvalidSuperBlock,
    NoSpace,
    OutOfRange,
    AlreadyFree,
}

impl From<BufferError> for FsError {
    fn from(value: BufferError) -> Self {
        Self::Buffer(value)
    }
}

pub struct FileSystem<D: BlockDevice> {
    superblock: SuperBlock,
    cache: BufferCache<D>,
}

impl<D: BlockDevice> FileSystem<D> {
    /// Read block 0 through the cache and validate every layout field before
    /// any bitmap block is touched.
    pub fn open(device: D) -> Result<Self, FsError> {
        let mut cache = BufferCache::new(device);
        let handle = cache.get(0)?;
        let superblock = SuperBlock::decode(cache.data(handle)?);
        cache.put(handle)?;
        if !superblock.validate() {
            return Err(FsError::InvalidSuperBlock);
        }
        Ok(Self { superblock, cache })
    }

    pub fn superblock(&self) -> SuperBlock {
        self.superblock
    }

    /// Allocate the first free data block and return its absolute block number.
    pub fn alloc_block(&mut self) -> Result<u32, FsError> {
        self.alloc_bitmap(
            self.superblock.data_bitmap_firstblock,
            self.superblock.data_bitmap_blocks,
            self.superblock.data_blocks,
            self.superblock.data_firstblock,
        )
    }

    /// Allocate the first free inode number. Inode numbers are bitmap-local
    /// indices, so no base offset is added.
    pub fn alloc_inode(&mut self) -> Result<u32, FsError> {
        self.alloc_bitmap(
            self.superblock.inode_bitmap_firstblock,
            self.superblock.inode_bitmap_blocks,
            self.superblock.total_inodes,
            0,
        )
    }

    pub fn free_block(&mut self, block_num: u32) -> Result<(), FsError> {
        if block_num < self.superblock.data_firstblock
            || block_num >= self.superblock.data_firstblock + self.superblock.data_blocks
        {
            return Err(FsError::OutOfRange);
        }
        self.free_bitmap(
            self.superblock.data_bitmap_firstblock,
            block_num - self.superblock.data_firstblock,
            self.superblock.data_blocks,
        )
    }

    pub fn free_inode(&mut self, inode_num: u32) -> Result<(), FsError> {
        if inode_num >= self.superblock.total_inodes {
            return Err(FsError::OutOfRange);
        }
        self.free_bitmap(
            self.superblock.inode_bitmap_firstblock,
            inode_num,
            self.superblock.total_inodes,
        )
    }

    /// Get a cache handle for any block inside the image. Validation happens
    /// before the device is asked to read, so an invalid user number cannot
    /// turn into an out-of-range DMA request.
    pub fn get_block(&mut self, block_num: u32) -> Result<BufferHandle, FsError> {
        if block_num >= self.superblock.total_blocks {
            return Err(FsError::OutOfRange);
        }
        Ok(self.cache.get(block_num)?)
    }

    pub fn put_block(&mut self, handle: BufferHandle) -> Result<(), FsError> {
        Ok(self.cache.put(handle)?)
    }

    pub fn block_data(&self, handle: BufferHandle) -> Result<&[u8; BLOCK_SIZE], FsError> {
        Ok(self.cache.data(handle)?)
    }

    pub fn block_data_mut(
        &mut self,
        handle: BufferHandle,
    ) -> Result<&mut [u8; BLOCK_SIZE], FsError> {
        Ok(self.cache.data_mut(handle)?)
    }

    pub fn write_block(&mut self, handle: BufferHandle) -> Result<(), FsError> {
        Ok(self.cache.write(handle)?)
    }

    pub fn flush_buffers(&mut self, count: usize) -> usize {
        self.cache.flush_inactive_pages(count)
    }

    pub fn buffer_orders(
        &self,
        active: &mut [u32; N_BUFFER],
        inactive: &mut [u32; N_BUFFER],
    ) -> (usize, usize) {
        (
            self.cache.active_order(active),
            self.cache.inactive_order(inactive),
        )
    }

    /// Count set bits in one bitmap. `data_bitmap` selects the data bitmap;
    /// otherwise the inode bitmap is scanned. Bits past the resource count in
    /// the final block are ignored.
    pub fn count_allocated(&mut self, data_bitmap: bool) -> Result<u32, FsError> {
        let (first, blocks, total) = if data_bitmap {
            (
                self.superblock.data_bitmap_firstblock,
                self.superblock.data_bitmap_blocks,
                self.superblock.data_blocks,
            )
        } else {
            (
                self.superblock.inode_bitmap_firstblock,
                self.superblock.inode_bitmap_blocks,
                self.superblock.total_inodes,
            )
        };

        let mut scanned = 0;
        let mut count = 0;
        for offset in 0..blocks {
            let valid = (total - scanned).min(BITS_PER_BLOCK);
            let handle = self.cache.get(first + offset)?;
            let bytes = self.cache.data(handle)?;
            for bit in 0..valid {
                if bytes[(bit / 8) as usize] & (1 << (bit % 8)) != 0 {
                    count += 1;
                }
            }
            self.cache.put(handle)?;
            scanned += valid;
        }
        Ok(count)
    }

    pub fn into_device(self) -> D {
        self.cache.into_device()
    }

    /// Scan bitmap blocks in order and set the first clear bit. `global_base`
    /// is added only when the caller exposes absolute data block numbers.
    fn alloc_bitmap(
        &mut self,
        first_block: u32,
        bitmap_blocks: u32,
        total_bits: u32,
        global_base: u32,
    ) -> Result<u32, FsError> {
        let mut scanned = 0;
        for offset in 0..bitmap_blocks {
            let valid = (total_bits - scanned).min(BITS_PER_BLOCK);
            let handle = self.cache.get(first_block + offset)?;
            let found = {
                let bytes = self.cache.data_mut(handle)?;
                let mut found = None;
                for bit in 0..valid {
                    let byte = (bit / 8) as usize;
                    let mask = 1_u8 << (bit % 8);
                    if bytes[byte] & mask == 0 {
                        bytes[byte] |= mask;
                        found = Some(bit);
                        break;
                    }
                }
                found
            };
            if let Some(bit) = found {
                self.cache.write(handle)?;
                self.cache.put(handle)?;
                return Ok(global_base + scanned + bit);
            }
            self.cache.put(handle)?;
            scanned += valid;
        }
        Err(FsError::NoSpace)
    }

    /// Clear a resource bit and persist the bitmap block. Releasing a resource
    /// that is already free is an error, so a double free cannot corrupt the
    /// bitmap while still appearing to succeed.
    fn free_bitmap(
        &mut self,
        first_block: u32,
        index: u32,
        total_bits: u32,
    ) -> Result<(), FsError> {
        if index >= total_bits {
            return Err(FsError::OutOfRange);
        }
        let bitmap_block = first_block + index / BITS_PER_BLOCK;
        let local_bit = index % BITS_PER_BLOCK;
        let handle = self.cache.get(bitmap_block)?;
        let was_set = {
            let bytes = self.cache.data_mut(handle)?;
            let byte = (local_bit / 8) as usize;
            let mask = 1_u8 << (local_bit % 8);
            let was_set = bytes[byte] & mask != 0;
            if was_set {
                bytes[byte] &= !mask;
            }
            was_set
        };
        if !was_set {
            self.cache.put(handle)?;
            return Err(FsError::AlreadyFree);
        }
        self.cache.write(handle)?;
        self.cache.put(handle)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::DiskError;
    use std::collections::BTreeMap;

    struct SparseDisk {
        total: u32,
        blocks: BTreeMap<u32, [u8; BLOCK_SIZE]>,
    }

    impl SparseDisk {
        fn formatted(sb: SuperBlock) -> Self {
            let mut first = [0; BLOCK_SIZE];
            sb.encode(&mut first);
            let mut blocks = BTreeMap::new();
            blocks.insert(0, first);
            Self {
                total: sb.total_blocks,
                blocks,
            }
        }
    }

    impl BlockDevice for SparseDisk {
        fn read_block(&mut self, block: u32, data: &mut [u8; BLOCK_SIZE]) -> Result<(), DiskError> {
            if block >= self.total {
                return Err(DiskError::OutOfRange);
            }
            *data = self.blocks.get(&block).copied().unwrap_or([0; BLOCK_SIZE]);
            Ok(())
        }

        fn write_block(&mut self, block: u32, data: &[u8; BLOCK_SIZE]) -> Result<(), DiskError> {
            if block >= self.total {
                return Err(DiskError::OutOfRange);
            }
            self.blocks.insert(block, *data);
            Ok(())
        }
    }

    #[test]
    fn open_rejects_a_bad_superblock() {
        let sb = SuperBlock::new(16, 16);
        let mut first = [0; BLOCK_SIZE];
        sb.encode(&mut first);
        first[0] ^= 0xff;
        let mut disk = SparseDisk::formatted(sb);
        disk.blocks.insert(0, first);
        assert_eq!(
            FileSystem::open(disk).err(),
            Some(FsError::InvalidSuperBlock)
        );
    }

    #[test]
    fn bitmap_crosses_block_boundary_and_reuses_freed_item() {
        let sb = SuperBlock::new(BITS_PER_BLOCK + 3, BITS_PER_BLOCK + 5);
        let mut fs = FileSystem::open(SparseDisk::formatted(sb)).unwrap();
        for expected in 0..=BITS_PER_BLOCK {
            assert_eq!(fs.alloc_inode().unwrap(), expected);
        }
        fs.free_inode(BITS_PER_BLOCK).unwrap();
        assert_eq!(fs.alloc_inode().unwrap(), BITS_PER_BLOCK);
        assert_eq!(fs.free_inode(sb.total_inodes), Err(FsError::OutOfRange));
    }

    #[test]
    fn allocation_is_persistent_and_rejects_double_free() {
        let sb = SuperBlock::new(32, 64);
        let disk = SparseDisk::formatted(sb);
        let mut fs = FileSystem::open(disk).unwrap();
        let block = fs.alloc_block().unwrap();
        assert_eq!(block, sb.data_firstblock);
        assert_eq!(fs.count_allocated(true).unwrap(), 1);
        fs.free_block(block).unwrap();
        assert_eq!(fs.free_block(block), Err(FsError::AlreadyFree));
        let disk = fs.into_device();
        let mut reopened = FileSystem::open(disk).unwrap();
        assert_eq!(reopened.count_allocated(true).unwrap(), 0);
    }

    #[test]
    fn exhausted_bitmap_reports_no_space_and_ignores_tail_bits() {
        let sb = SuperBlock::new(3, 3);
        let mut fs = FileSystem::open(SparseDisk::formatted(sb)).unwrap();
        assert_eq!(fs.alloc_inode().unwrap(), 0);
        assert_eq!(fs.alloc_inode().unwrap(), 1);
        assert_eq!(fs.alloc_inode().unwrap(), 2);
        assert_eq!(fs.alloc_inode(), Err(FsError::NoSpace));
        assert_eq!(fs.free_inode(3), Err(FsError::OutOfRange));
    }
}
