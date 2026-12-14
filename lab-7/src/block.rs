use crate::layout::BLOCK_SIZE;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiskError {
    Io,
    OutOfRange,
}

pub trait BlockDevice {
    fn read_block(&mut self, block: u32, data: &mut [u8; BLOCK_SIZE]) -> Result<(), DiskError>;

    fn write_block(&mut self, block: u32, data: &[u8; BLOCK_SIZE]) -> Result<(), DiskError>;
}
