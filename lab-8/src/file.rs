use core::ops::{Deref, DerefMut};

use crate::block::BlockDevice;
use crate::fs::{FileSystem, FsError};
use crate::layout::BLOCK_SIZE;
use crate::ondisk::{
    DirEntry, DiskInode, DIR_ENTRY_BYTES, INDEX_ENTRIES, INODE_BYTES, KIND_DIR, KIND_FILE,
    N_DIRECT, N_INDIRECT1,
};

const CACHE_SLOTS: usize = 16;
const MAX_FILE_BLOCKS: usize =
    N_DIRECT + N_INDIRECT1 * INDEX_ENTRIES + INDEX_ENTRIES * INDEX_ENTRIES;
pub type InodeHandle = usize;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileError {
    Disk(FsError),
    InvalidInode,
    Busy,
    NotDirectory,
    InvalidName,
    DuplicateName,
    NotFound,
    TooLarge,
}

impl From<FsError> for FileError {
    fn from(error: FsError) -> Self {
        Self::Disk(error)
    }
}

#[derive(Clone, Copy)]
struct InodeSlot {
    inum: u32,
    refs: u32,
    valid: bool,
    disk: DiskInode,
}

impl InodeSlot {
    const EMPTY: Self = Self {
        inum: 0,
        refs: 0,
        valid: false,
        disk: DiskInode::new(0, 0),
    };
}

/// The Lab 7 block cache remains the only owner of the device. All operations on this
/// layer are serialized by the kernel's filesystem SleepLock; host tests use &mut self.
pub struct FileLayer<D: BlockDevice> {
    base: FileSystem<D>,
    slots: [InodeSlot; CACHE_SLOTS],
}

impl<D: BlockDevice> Deref for FileLayer<D> {
    type Target = FileSystem<D>;
    fn deref(&self) -> &Self::Target {
        &self.base
    }
}
impl<D: BlockDevice> DerefMut for FileLayer<D> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.base
    }
}

impl<D: BlockDevice> FileLayer<D> {
    pub fn from_fs(base: FileSystem<D>) -> Self {
        Self {
            base,
            slots: [InodeSlot::EMPTY; CACHE_SLOTS],
        }
    }
    pub fn open(device: D) -> Result<Self, FileError> {
        Ok(Self::from_fs(FileSystem::open(device)?))
    }
    pub fn into_device(self) -> D {
        self.base.into_device()
    }

    fn slot(&self, handle: InodeHandle) -> Result<InodeSlot, FileError> {
        self.slots
            .get(handle)
            .copied()
            .filter(|slot| slot.valid && slot.refs > 0)
            .ok_or(FileError::InvalidInode)
    }

    fn vacant_slot(&self) -> Result<usize, FileError> {
        self.slots
            .iter()
            .position(|slot| !slot.valid || slot.refs == 0)
            .ok_or(FileError::Busy)
    }

    fn load_disk_inode(&mut self, inum: u32) -> Result<DiskInode, FileError> {
        let sb = self.base.superblock();
        if inum >= sb.total_inodes {
            return Err(FileError::InvalidInode);
        }
        let per_block = BLOCK_SIZE / INODE_BYTES;
        let block = sb.inode_firstblock + inum / per_block as u32;
        let offset = inum as usize % per_block * INODE_BYTES;
        let handle = self.base.get_block(block)?;
        let inode = DiskInode::decode(&self.base.block_data(handle)?[offset..offset + INODE_BYTES]);
        self.base.put_block(handle)?;
        Ok(inode)
    }

    fn store_disk_inode(&mut self, inum: u32, inode: DiskInode) -> Result<(), FileError> {
        let sb = self.base.superblock();
        if inum >= sb.total_inodes {
            return Err(FileError::InvalidInode);
        }
        let per_block = BLOCK_SIZE / INODE_BYTES;
        let block = sb.inode_firstblock + inum / per_block as u32;
        let offset = inum as usize % per_block * INODE_BYTES;
        let handle = self.base.get_block(block)?;
        inode.encode(&mut self.base.block_data_mut(handle)?[offset..offset + INODE_BYTES]);
        self.base.write_block(handle)?;
        self.base.put_block(handle)?;
        Ok(())
    }

    pub fn inode_get(&mut self, inum: u32) -> Result<InodeHandle, FileError> {
        if let Some(index) = self
            .slots
            .iter()
            .position(|slot| slot.valid && slot.inum == inum)
        {
            self.slots[index].refs += 1;
            return Ok(index);
        }
        let index = self.vacant_slot()?;
        let disk = self.load_disk_inode(inum)?;
        if disk.kind != KIND_FILE && disk.kind != KIND_DIR {
            return Err(FileError::InvalidInode);
        }
        self.slots[index] = InodeSlot {
            inum,
            refs: 1,
            valid: true,
            disk,
        };
        Ok(index)
    }

    pub fn inode_create(&mut self, kind: u16) -> Result<InodeHandle, FileError> {
        if kind != KIND_FILE && kind != KIND_DIR {
            return Err(FileError::InvalidInode);
        }
        let index = self.vacant_slot()?;
        let inum = self.base.alloc_inode()?;
        let disk = DiskInode::new(kind, 0);
        self.store_disk_inode(inum, disk)?;
        self.slots[index] = InodeSlot {
            inum,
            refs: 1,
            valid: true,
            disk,
        };
        Ok(index)
    }

    pub fn inode_dup(&mut self, handle: InodeHandle) -> Result<InodeHandle, FileError> {
        self.slot(handle)?;
        self.slots[handle].refs += 1;
        Ok(handle)
    }

    pub fn inode_info(&self, handle: InodeHandle) -> Result<(u32, DiskInode, u32), FileError> {
        let slot = self.slot(handle)?;
        Ok((slot.inum, slot.disk, slot.refs))
    }

    fn change_link(&mut self, handle: InodeHandle, delta: i8) -> Result<(), FileError> {
        let slot = self.slot(handle)?;
        let mut disk = slot.disk;
        disk.nlink = if delta > 0 {
            disk.nlink.checked_add(delta as u16)
        } else {
            disk.nlink.checked_sub((-delta) as u16)
        }
        .ok_or(FileError::InvalidInode)?;
        self.store_disk_inode(slot.inum, disk)?;
        self.slots[handle].disk = disk;
        Ok(())
    }

    pub fn inode_put(&mut self, handle: InodeHandle) -> Result<(), FileError> {
        let slot = self.slot(handle)?;
        if slot.refs == 1 && slot.disk.nlink == 0 {
            self.free_inode_blocks(&slot.disk)?;
            self.store_disk_inode(slot.inum, DiskInode::new(0, 0))?;
            self.base.free_inode(slot.inum)?;
            self.slots[handle] = InodeSlot::EMPTY;
        } else {
            self.slots[handle].refs -= 1;
        }
        Ok(())
    }

    fn alloc_zero_block(&mut self) -> Result<u32, FileError> {
        let block = self.base.alloc_block()?;
        let handle = self.base.get_block(block)?;
        self.base.block_data_mut(handle)?.fill(0);
        self.base.write_block(handle)?;
        self.base.put_block(handle)?;
        Ok(block)
    }

    fn index_get(&mut self, block: u32, index: usize) -> Result<u32, FileError> {
        if index >= INDEX_ENTRIES {
            return Err(FileError::TooLarge);
        }
        let handle = self.base.get_block(block)?;
        let offset = index * 4;
        let value = u32::from_le_bytes(
            self.base.block_data(handle)?[offset..offset + 4]
                .try_into()
                .unwrap(),
        );
        self.base.put_block(handle)?;
        Ok(value)
    }

    fn index_set(&mut self, block: u32, index: usize, value: u32) -> Result<(), FileError> {
        if index >= INDEX_ENTRIES {
            return Err(FileError::TooLarge);
        }
        let handle = self.base.get_block(block)?;
        let offset = index * 4;
        self.base.block_data_mut(handle)?[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        self.base.write_block(handle)?;
        self.base.put_block(handle)?;
        Ok(())
    }

    fn data_block(
        &mut self,
        inode: &mut DiskInode,
        logical: usize,
        allocate: bool,
    ) -> Result<u32, FileError> {
        if logical >= MAX_FILE_BLOCKS {
            return Err(FileError::TooLarge);
        }
        if logical < N_DIRECT {
            if inode.direct[logical] == 0 && allocate {
                inode.direct[logical] = self.alloc_zero_block()?;
            }
            return Ok(inode.direct[logical]);
        }
        let mut offset = logical - N_DIRECT;
        if offset < N_INDIRECT1 * INDEX_ENTRIES {
            let first = offset / INDEX_ENTRIES;
            if inode.indirect1[first] == 0 {
                if !allocate {
                    return Ok(0);
                }
                inode.indirect1[first] = self.alloc_zero_block()?;
            }
            let root = inode.indirect1[first];
            let entry = offset % INDEX_ENTRIES;
            let mut data = self.index_get(root, entry)?;
            if data == 0 && allocate {
                data = self.alloc_zero_block()?;
                self.index_set(root, entry, data)?;
            }
            return Ok(data);
        }
        offset -= N_INDIRECT1 * INDEX_ENTRIES;
        if inode.indirect2 == 0 {
            if !allocate {
                return Ok(0);
            }
            inode.indirect2 = self.alloc_zero_block()?;
        }
        let first = offset / INDEX_ENTRIES;
        let second = offset % INDEX_ENTRIES;
        let mut child = self.index_get(inode.indirect2, first)?;
        if child == 0 {
            if !allocate {
                return Ok(0);
            }
            child = self.alloc_zero_block()?;
            self.index_set(inode.indirect2, first, child)?;
        }
        let mut data = self.index_get(child, second)?;
        if data == 0 && allocate {
            data = self.alloc_zero_block()?;
            self.index_set(child, second, data)?;
        }
        Ok(data)
    }

    pub fn inode_read(
        &mut self,
        handle: InodeHandle,
        offset: u32,
        out: &mut [u8],
    ) -> Result<usize, FileError> {
        let mut inode = self.slot(handle)?.disk;
        if offset >= inode.size {
            return Ok(0);
        }
        let len = out.len().min((inode.size - offset) as usize);
        let mut done = 0;
        while done < len {
            let position = offset as usize + done;
            let chunk = (BLOCK_SIZE - position % BLOCK_SIZE).min(len - done);
            let block = self.data_block(&mut inode, position / BLOCK_SIZE, false)?;
            if block == 0 {
                out[done..done + chunk].fill(0);
            } else {
                let buffer = self.base.get_block(block)?;
                out[done..done + chunk].copy_from_slice(
                    &self.base.block_data(buffer)?
                        [position % BLOCK_SIZE..position % BLOCK_SIZE + chunk],
                );
                self.base.put_block(buffer)?;
            }
            done += chunk;
        }
        Ok(done)
    }

    pub fn inode_write(
        &mut self,
        handle: InodeHandle,
        offset: u32,
        input: &[u8],
    ) -> Result<usize, FileError> {
        let slot = self.slot(handle)?;
        let end = (offset as usize)
            .checked_add(input.len())
            .ok_or(FileError::TooLarge)?;
        if end > u32::MAX as usize || end > MAX_FILE_BLOCKS * BLOCK_SIZE {
            return Err(FileError::TooLarge);
        }
        let mut inode = slot.disk;
        let mut done = 0;
        while done < input.len() {
            let position = offset as usize + done;
            let chunk = (BLOCK_SIZE - position % BLOCK_SIZE).min(input.len() - done);
            let block = self.data_block(&mut inode, position / BLOCK_SIZE, true)?;
            let buffer = self.base.get_block(block)?;
            self.base.block_data_mut(buffer)?[position % BLOCK_SIZE..position % BLOCK_SIZE + chunk]
                .copy_from_slice(&input[done..done + chunk]);
            self.base.write_block(buffer)?;
            self.base.put_block(buffer)?;
            done += chunk;
        }
        inode.size = inode.size.max(end as u32);
        self.store_disk_inode(slot.inum, inode)?;
        self.slots[handle].disk = inode;
        Ok(done)
    }

    fn free_inode_blocks(&mut self, inode: &DiskInode) -> Result<(), FileError> {
        for &block in &inode.direct {
            if block != 0 {
                self.base.free_block(block)?;
            }
        }
        for &root in &inode.indirect1 {
            if root == 0 {
                continue;
            }
            for index in 0..INDEX_ENTRIES {
                let data = self.index_get(root, index)?;
                if data != 0 {
                    self.base.free_block(data)?;
                }
            }
            self.base.free_block(root)?;
        }
        if inode.indirect2 != 0 {
            for first in 0..INDEX_ENTRIES {
                let child = self.index_get(inode.indirect2, first)?;
                if child == 0 {
                    continue;
                }
                for second in 0..INDEX_ENTRIES {
                    let data = self.index_get(child, second)?;
                    if data != 0 {
                        self.base.free_block(data)?;
                    }
                }
                self.base.free_block(child)?;
            }
            self.base.free_block(inode.indirect2)?;
        }
        Ok(())
    }

    pub fn dir_search(
        &mut self,
        directory: InodeHandle,
        name: &str,
    ) -> Result<Option<u32>, FileError> {
        let disk = self.slot(directory)?.disk;
        if disk.kind != KIND_DIR {
            return Err(FileError::NotDirectory);
        }
        let mut bytes = [0; DIR_ENTRY_BYTES];
        for offset in (0..disk.size as usize).step_by(DIR_ENTRY_BYTES) {
            if self.inode_read(directory, offset as u32, &mut bytes)? != DIR_ENTRY_BYTES {
                return Err(FileError::InvalidInode);
            }
            let entry = DirEntry::decode(&bytes);
            if entry.matches(name) {
                return Ok(Some(entry.inum));
            }
        }
        Ok(None)
    }

    pub fn dir_create(
        &mut self,
        directory: InodeHandle,
        name: &str,
        child: InodeHandle,
    ) -> Result<(), FileError> {
        let entry = DirEntry::named(name, self.slot(child)?.inum).ok_or(FileError::InvalidName)?;
        let disk = self.slot(directory)?.disk;
        if disk.kind != KIND_DIR {
            return Err(FileError::NotDirectory);
        }
        if self.dir_search(directory, name)?.is_some() {
            return Err(FileError::DuplicateName);
        }
        let mut bytes = [0; DIR_ENTRY_BYTES];
        let mut target = disk.size as usize;
        for offset in (0..disk.size as usize).step_by(DIR_ENTRY_BYTES) {
            self.inode_read(directory, offset as u32, &mut bytes)?;
            if DirEntry::decode(&bytes).name[0] == 0 {
                target = offset;
                break;
            }
        }
        if target >= BLOCK_SIZE {
            return Err(FileError::TooLarge);
        }
        entry.encode(&mut bytes);
        self.inode_write(directory, target as u32, &bytes)?;
        self.change_link(child, 1)?;
        Ok(())
    }

    pub fn dir_remove(&mut self, directory: InodeHandle, name: &str) -> Result<u32, FileError> {
        if name == "." || name == ".." {
            return Err(FileError::InvalidName);
        }
        let disk = self.slot(directory)?.disk;
        if disk.kind != KIND_DIR {
            return Err(FileError::NotDirectory);
        }
        let mut bytes = [0; DIR_ENTRY_BYTES];
        for offset in (0..disk.size as usize).step_by(DIR_ENTRY_BYTES) {
            self.inode_read(directory, offset as u32, &mut bytes)?;
            let entry = DirEntry::decode(&bytes);
            if entry.matches(name) {
                let child = self.inode_get(entry.inum)?;
                DirEntry::EMPTY.encode(&mut bytes);
                self.inode_write(directory, offset as u32, &bytes)?;
                self.change_link(child, -1)?;
                self.inode_put(child)?;
                return Ok(entry.inum);
            }
        }
        Err(FileError::NotFound)
    }

    pub fn init_directory(&mut self, directory: InodeHandle, parent: u32) -> Result<(), FileError> {
        let slot = self.slot(directory)?;
        if slot.disk.kind != KIND_DIR || slot.disk.size != 0 {
            return Err(FileError::NotDirectory);
        }
        let mut bytes = [0; DIR_ENTRY_BYTES * 2];
        DirEntry::named(".", slot.inum)
            .unwrap()
            .encode(&mut bytes[..DIR_ENTRY_BYTES]);
        DirEntry::named("..", parent)
            .unwrap()
            .encode(&mut bytes[DIR_ENTRY_BYTES..]);
        self.inode_write(directory, 0, &bytes)?;
        self.change_link(directory, 1)?;
        Ok(())
    }

    pub fn path_lookup(&mut self, path: &str) -> Result<InodeHandle, FileError> {
        if !path.starts_with('/') {
            return Err(FileError::InvalidName);
        }
        let mut current = self.inode_get(0)?;
        for part in path.split('/').filter(|part| !part.is_empty()) {
            current = self.descend(current, part)?;
        }
        Ok(current)
    }

    fn descend(&mut self, current: InodeHandle, part: &str) -> Result<InodeHandle, FileError> {
        let next = match self.dir_search(current, part) {
            Ok(Some(inum)) => self.inode_get(inum),
            Ok(None) => Err(FileError::NotFound),
            Err(error) => Err(error),
        };
        self.inode_put(current)?;
        next
    }

    pub fn path_parent<'a>(&mut self, path: &'a str) -> Result<(InodeHandle, &'a str), FileError> {
        if !path.starts_with('/') {
            return Err(FileError::InvalidName);
        }
        let mut parts = path.split('/').filter(|part| !part.is_empty()).peekable();
        let mut current = self.inode_get(0)?;
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                return Ok((current, part));
            }
            current = self.descend(current, part)?;
        }
        self.inode_put(current)?;
        Err(FileError::InvalidName)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::DiskError;
    use crate::buffer::N_BUFFER;
    use crate::layout::SuperBlock;
    use std::collections::BTreeMap;

    struct MemoryDisk {
        total: u32,
        blocks: BTreeMap<u32, [u8; BLOCK_SIZE]>,
    }

    impl MemoryDisk {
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

    impl BlockDevice for MemoryDisk {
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

    fn layer(inodes: u32, data_blocks: u32) -> FileLayer<MemoryDisk> {
        let sb = SuperBlock::new(inodes, data_blocks);
        FileLayer::open(MemoryDisk::formatted(sb)).unwrap()
    }

    fn make_root(fs: &mut FileLayer<MemoryDisk>) -> InodeHandle {
        let root = fs.inode_create(KIND_DIR).unwrap();
        fs.init_directory(root, 0).unwrap();
        root
    }

    #[test]
    fn inode_refs_defer_reclaim_until_the_last_handle_is_put() {
        let mut fs = layer(16, 64);
        let before = fs.count_allocated(false).unwrap();
        let one = fs.inode_create(KIND_FILE).unwrap();
        let two = fs.inode_create(KIND_FILE).unwrap();
        let duplicate = fs.inode_dup(one).unwrap();
        assert_eq!(one, duplicate);
        assert_eq!(fs.count_allocated(false).unwrap(), before + 2);

        fs.inode_put(one).unwrap();
        assert_eq!(fs.count_allocated(false).unwrap(), before + 2);
        fs.inode_put(duplicate).unwrap();
        assert_eq!(fs.count_allocated(false).unwrap(), before + 1);
        fs.inode_put(two).unwrap();
        assert_eq!(fs.count_allocated(false).unwrap(), before);
    }

    #[test]
    fn cross_block_writes_read_back_across_both_index_boundaries() {
        let mut fs = layer(16, 4096);
        let base_blocks = fs.count_allocated(true).unwrap();
        let file = fs.inode_create(KIND_FILE).unwrap();
        let direct_edge = (N_DIRECT * BLOCK_SIZE - 2) as u32;
        let double_edge = ((N_DIRECT + N_INDIRECT1 * INDEX_ENTRIES) * BLOCK_SIZE - 2) as u32;
        assert_eq!(fs.inode_write(file, direct_edge, b"DIRE").unwrap(), 4);
        assert_eq!(fs.inode_write(file, double_edge, b"DOUB").unwrap(), 4);

        let mut bytes = [0; 4];
        assert_eq!(fs.inode_read(file, direct_edge, &mut bytes).unwrap(), 4);
        assert_eq!(&bytes, b"DIRE");
        assert_eq!(fs.inode_read(file, double_edge, &mut bytes).unwrap(), 4);
        assert_eq!(&bytes, b"DOUB");

        // A hole in the sparse region must read as zero, including after the
        // buffer cache has evicted and reloaded the blocks.
        fs.flush_buffers(N_BUFFER);
        assert_eq!(fs.inode_read(file, 0, &mut bytes).unwrap(), 4);
        assert_eq!(bytes, [0; 4]);

        fs.inode_put(file).unwrap();
        assert_eq!(fs.count_allocated(true).unwrap(), base_blocks);
    }

    #[test]
    fn directory_entries_duplicates_removal_and_paths() {
        let mut fs = layer(16, 64);
        let root = make_root(&mut fs);
        let folder = fs.inode_create(KIND_DIR).unwrap();
        fs.init_directory(folder, 0).unwrap();
        fs.dir_create(root, "AAA", folder).unwrap();
        let file = fs.inode_create(KIND_FILE).unwrap();
        fs.inode_write(file, 0, b"nested").unwrap();
        fs.dir_create(folder, "BBB", file).unwrap();
        fs.dir_create(root, "small.txt", file).unwrap();
        assert_eq!(
            fs.dir_create(root, "small.txt", file),
            Err(FileError::DuplicateName)
        );

        let nested = fs.path_lookup("/AAA/BBB").unwrap();
        let mut bytes = [0; 6];
        assert_eq!(fs.inode_read(nested, 0, &mut bytes).unwrap(), 6);
        assert_eq!(&bytes, b"nested");
        fs.inode_put(nested).unwrap();

        let (parent, name) = fs.path_parent("/AAA/BBB").unwrap();
        assert_eq!(name, "BBB");
        let file_inum = fs.inode_info(file).unwrap().0;
        assert_eq!(fs.dir_search(parent, name).unwrap(), Some(file_inum));
        fs.inode_put(parent).unwrap();

        assert_eq!(fs.path_lookup("/AAA/missing"), Err(FileError::NotFound));
        assert_eq!(
            fs.path_lookup("/small.txt/child"),
            Err(FileError::NotDirectory)
        );
        assert!(fs.path_lookup("relative").is_err());

        fs.dir_remove(root, "small.txt").unwrap();
        assert_eq!(fs.dir_search(root, "small.txt"), Ok(None));
        assert_eq!(fs.dir_remove(root, "."), Err(FileError::InvalidName));
        fs.inode_put(file).unwrap();
        fs.inode_put(folder).unwrap();
        fs.inode_put(root).unwrap();
    }

    #[test]
    fn cached_inode_is_shared_and_slot_reuse_reloads_new_blocks() {
        let mut fs = layer(16, 64);
        let file = fs.inode_create(KIND_FILE).unwrap();
        fs.inode_write(file, BLOCK_SIZE as u32 - 2, b"ok").unwrap();
        fs.flush_buffers(N_BUFFER);
        let mut bytes = [0; 2];
        assert_eq!(
            fs.inode_read(file, BLOCK_SIZE as u32 - 2, &mut bytes)
                .unwrap(),
            2
        );
        assert_eq!(&bytes, b"ok");
        let inum = fs.inode_info(file).unwrap().0;
        let again = fs.inode_get(inum).unwrap();
        assert_eq!(again, file);
        fs.inode_put(again).unwrap();
        fs.inode_put(file).unwrap();
    }
}
