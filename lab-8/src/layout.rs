pub const FS_MAGIC: u32 = 0x1234_1234;
pub const BLOCK_SIZE: usize = 4096;
pub const BITS_PER_BLOCK: u32 = (BLOCK_SIZE * 8) as u32;
pub const INODE_SIZE: u32 = 64;
pub const DEFAULT_INODES: u32 = 1024;
pub const DEFAULT_DATA_BLOCKS: u32 = 8192;

pub const fn div_ceil(value: u32, divisor: u32) -> u32 {
    (value + divisor - 1) / divisor
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SuperBlock {
    pub magic_num: u32,
    pub block_size: u32,
    pub total_blocks: u32,
    pub total_inodes: u32,
    pub inode_bitmap_firstblock: u32,
    pub inode_bitmap_blocks: u32,
    pub inode_firstblock: u32,
    pub inode_blocks: u32,
    pub data_bitmap_firstblock: u32,
    pub data_bitmap_blocks: u32,
    pub data_firstblock: u32,
    pub data_blocks: u32,
}

impl SuperBlock {
    pub const WORDS: usize = 12;

    pub const fn new(total_inodes: u32, data_blocks: u32) -> Self {
        let inode_bitmap_blocks = div_ceil(total_inodes, BITS_PER_BLOCK);
        let inode_blocks = div_ceil(total_inodes, BLOCK_SIZE as u32 / INODE_SIZE);
        let data_bitmap_blocks = div_ceil(data_blocks, BITS_PER_BLOCK);
        let inode_bitmap_firstblock = 1;
        let inode_firstblock = inode_bitmap_firstblock + inode_bitmap_blocks;
        let data_bitmap_firstblock = inode_firstblock + inode_blocks;
        let data_firstblock = data_bitmap_firstblock + data_bitmap_blocks;
        Self {
            magic_num: FS_MAGIC,
            block_size: BLOCK_SIZE as u32,
            total_blocks: data_firstblock + data_blocks,
            total_inodes,
            inode_bitmap_firstblock,
            inode_bitmap_blocks,
            inode_firstblock,
            inode_blocks,
            data_bitmap_firstblock,
            data_bitmap_blocks,
            data_firstblock,
            data_blocks,
        }
    }

    pub fn encode(&self, block: &mut [u8; BLOCK_SIZE]) {
        block.fill(0);
        let words = [
            self.magic_num,
            self.block_size,
            self.total_blocks,
            self.total_inodes,
            self.inode_bitmap_firstblock,
            self.inode_bitmap_blocks,
            self.inode_firstblock,
            self.inode_blocks,
            self.data_bitmap_firstblock,
            self.data_bitmap_blocks,
            self.data_firstblock,
            self.data_blocks,
        ];
        for (index, word) in words.iter().enumerate() {
            block[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
    }

    pub fn decode(block: &[u8; BLOCK_SIZE]) -> Self {
        let mut words = [0_u32; Self::WORDS];
        for (index, word) in words.iter_mut().enumerate() {
            let offset = index * 4;
            *word = u32::from_le_bytes([
                block[offset],
                block[offset + 1],
                block[offset + 2],
                block[offset + 3],
            ]);
        }
        Self {
            magic_num: words[0],
            block_size: words[1],
            total_blocks: words[2],
            total_inodes: words[3],
            inode_bitmap_firstblock: words[4],
            inode_bitmap_blocks: words[5],
            inode_firstblock: words[6],
            inode_blocks: words[7],
            data_bitmap_firstblock: words[8],
            data_bitmap_blocks: words[9],
            data_firstblock: words[10],
            data_blocks: words[11],
        }
    }

    pub fn validate(&self) -> bool {
        self.magic_num == FS_MAGIC
            && self.block_size == BLOCK_SIZE as u32
            && self.inode_bitmap_firstblock == 1
            && self.inode_bitmap_blocks == div_ceil(self.total_inodes, BITS_PER_BLOCK)
            && self.inode_firstblock == self.inode_bitmap_firstblock + self.inode_bitmap_blocks
            && self.inode_blocks == div_ceil(self.total_inodes, BLOCK_SIZE as u32 / INODE_SIZE)
            && self.data_bitmap_firstblock == self.inode_firstblock + self.inode_blocks
            && self.data_bitmap_blocks == div_ceil(self.data_blocks, BITS_PER_BLOCK)
            && self.data_firstblock == self.data_bitmap_firstblock + self.data_bitmap_blocks
            && self.total_blocks == self.data_firstblock + self.data_blocks
    }
}

impl Default for SuperBlock {
    fn default() -> Self {
        Self::new(DEFAULT_INODES, DEFAULT_DATA_BLOCKS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn superblock_round_trip_and_layout_are_stable() {
        let expected = SuperBlock::new(1024, 8192);
        let mut block = [0xaa; BLOCK_SIZE];
        expected.encode(&mut block);
        let decoded = SuperBlock::decode(&block);
        assert_eq!(decoded, expected);
        assert!(decoded.validate());
        assert_eq!(decoded.inode_bitmap_firstblock, 1);
        assert_eq!(decoded.inode_firstblock, 2);
        assert_eq!(decoded.data_bitmap_firstblock, 18);
        assert_eq!(decoded.data_firstblock, 19);
        assert_eq!(decoded.total_blocks, 8211);
        assert!(block[SuperBlock::WORDS * 4..].iter().all(|byte| *byte == 0));
    }
}
