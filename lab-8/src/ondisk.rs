use crate::layout::BLOCK_SIZE;

pub const INODE_BYTES: usize = 64;
pub const DIR_ENTRY_BYTES: usize = 32;
pub const DIR_NAME_BYTES: usize = 28;
pub const N_DIRECT: usize = 10;
pub const N_INDIRECT1: usize = 2;
pub const INDEX_ENTRIES: usize = BLOCK_SIZE / 4;
pub const KIND_FILE: u16 = 1;
pub const KIND_DIR: u16 = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DiskInode {
    pub kind: u16,
    pub nlink: u16,
    pub size: u32,
    pub direct: [u32; N_DIRECT],
    pub indirect1: [u32; N_INDIRECT1],
    pub indirect2: u32,
}

impl DiskInode {
    pub const fn new(kind: u16, nlink: u16) -> Self {
        Self {
            kind,
            nlink,
            size: 0,
            direct: [0; N_DIRECT],
            indirect1: [0; N_INDIRECT1],
            indirect2: 0,
        }
    }

    pub fn decode(bytes: &[u8]) -> Self {
        let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        let u32_at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let mut direct = [0; N_DIRECT];
        let mut indirect1 = [0; N_INDIRECT1];
        for (i, word) in direct.iter_mut().enumerate() {
            *word = u32_at(8 + i * 4);
        }
        for (i, word) in indirect1.iter_mut().enumerate() {
            *word = u32_at(48 + i * 4);
        }
        Self {
            kind: u16_at(0),
            nlink: u16_at(2),
            size: u32_at(4),
            direct,
            indirect1,
            indirect2: u32_at(56),
        }
    }

    pub fn encode(&self, bytes: &mut [u8]) {
        bytes[..INODE_BYTES].fill(0);
        bytes[0..2].copy_from_slice(&self.kind.to_le_bytes());
        bytes[2..4].copy_from_slice(&self.nlink.to_le_bytes());
        bytes[4..8].copy_from_slice(&self.size.to_le_bytes());
        for (i, word) in self.direct.iter().enumerate() {
            bytes[8 + i * 4..12 + i * 4].copy_from_slice(&word.to_le_bytes());
        }
        for (i, word) in self.indirect1.iter().enumerate() {
            bytes[48 + i * 4..52 + i * 4].copy_from_slice(&word.to_le_bytes());
        }
        bytes[56..60].copy_from_slice(&self.indirect2.to_le_bytes());
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DirEntry {
    pub name: [u8; DIR_NAME_BYTES],
    pub inum: u32,
}

impl DirEntry {
    pub const EMPTY: Self = Self {
        name: [0; DIR_NAME_BYTES],
        inum: 0,
    };

    pub fn named(name: &str, inum: u32) -> Option<Self> {
        let source = name.as_bytes();
        if source.is_empty()
            || source.len() >= DIR_NAME_BYTES
            || source.contains(&b'/')
            || source.contains(&0)
        {
            return None;
        }
        let mut entry = Self::EMPTY;
        entry.name[..source.len()].copy_from_slice(source);
        entry.inum = inum;
        Some(entry)
    }

    pub fn matches(&self, name: &str) -> bool {
        let end = self
            .name
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(DIR_NAME_BYTES);
        self.name[0] != 0 && &self.name[..end] == name.as_bytes()
    }

    pub fn decode(bytes: &[u8]) -> Self {
        let mut name = [0; DIR_NAME_BYTES];
        name.copy_from_slice(&bytes[..DIR_NAME_BYTES]);
        Self {
            name,
            inum: u32::from_le_bytes(bytes[28..32].try_into().unwrap()),
        }
    }

    pub fn encode(&self, bytes: &mut [u8]) {
        bytes[..DIR_NAME_BYTES].copy_from_slice(&self.name);
        bytes[28..32].copy_from_slice(&self.inum.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_structures_have_stable_bytes() {
        let mut raw = [0xff; INODE_BYTES];
        let mut inode = DiskInode::new(KIND_FILE, 1);
        inode.size = 123;
        inode.direct[0] = 19;
        inode.encode(&mut raw);
        assert_eq!(DiskInode::decode(&raw), inode);
        assert_eq!(&raw[60..64], &[0; 4]);
        let entry = DirEntry::named("ABCD.txt", 7).unwrap();
        let mut bytes = [0; DIR_ENTRY_BYTES];
        entry.encode(&mut bytes);
        assert_eq!(DirEntry::decode(&bytes), entry);
        assert!(entry.matches("ABCD.txt"));
        assert!(!entry.matches("abcd.txt"));
    }
}
