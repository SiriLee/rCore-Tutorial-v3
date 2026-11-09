//! Fixed first user program, encoded as a minimal ELF64 image at compile time.
//!
//! User instructions (entry `0x1000`):
//!
//! ```text
//! addi a7, x0, 1   # SYS_HELLOWORLD
//! ecall
//! ecall
//! 1: j 1b
//! ```
//!
//! The two `ecall`s must both be inside `p_filesz`; the loader copies the four
//! instructions into the code page and zero-fills the rest of `p_memsz`.

use crate::process::USER_ENTRY;

const ELF_HEADER_SIZE: usize = 64;
const ELF_PROGRAM_HEADER_SIZE: usize = 56;
const CODE_OFFSET: usize = ELF_HEADER_SIZE + ELF_PROGRAM_HEADER_SIZE;
const IMAGE_SIZE: usize = CODE_OFFSET + 4 * core::mem::size_of::<u32>();

/// Length of the embedded image, exposed for malformed-ELF self-tests.
pub const USER_ELF_LEN: usize = IMAGE_SIZE;
const SEGMENT_MEMSZ: usize = 0x100;

const USER_CODE: [u32; 4] = [
    0x0010_0893, // addi a7, x0, 1
    0x0000_0073, // ecall
    0x0000_0073, // ecall
    0x0000_006f, // j .
];

const fn put_u16(buffer: &mut [u8], offset: usize, value: u16) {
    buffer[offset] = value as u8;
    buffer[offset + 1] = (value >> 8) as u8;
}

const fn put_u32(buffer: &mut [u8], offset: usize, value: u32) {
    let mut index = 0;
    while index < 4 {
        buffer[offset + index] = (value >> (8 * index)) as u8;
        index += 1;
    }
}

const fn put_u64(buffer: &mut [u8], offset: usize, value: u64) {
    let mut index = 0;
    while index < 8 {
        buffer[offset + index] = (value >> (8 * index)) as u8;
        index += 1;
    }
}

const fn build_user_elf() -> [u8; IMAGE_SIZE] {
    let mut image = [0u8; IMAGE_SIZE];

    // e_ident: ELF64, little-endian, current version.
    image[0] = 0x7f;
    image[1] = b'E';
    image[2] = b'L';
    image[3] = b'F';
    image[4] = 2;
    image[5] = 1;
    image[6] = 1;

    put_u16(&mut image, 16, 2); // e_type = ET_EXEC
    put_u16(&mut image, 18, 243); // e_machine = EM_RISCV
    put_u32(&mut image, 20, 1); // e_version
    put_u64(&mut image, 24, USER_ENTRY as u64); // e_entry
    put_u64(&mut image, 32, ELF_HEADER_SIZE as u64); // e_phoff
    put_u16(&mut image, 52, ELF_HEADER_SIZE as u16); // e_ehsize
    put_u16(&mut image, 54, ELF_PROGRAM_HEADER_SIZE as u16); // e_phentsize
    put_u16(&mut image, 56, 1); // e_phnum

    // The only program header: one read/execute PT_LOAD segment.
    put_u32(&mut image, 64, 1); // p_type = PT_LOAD
    put_u32(&mut image, 68, 4 | 1); // p_flags = PF_R | PF_X
    put_u64(&mut image, 72, CODE_OFFSET as u64); // p_offset
    put_u64(&mut image, 80, USER_ENTRY as u64); // p_vaddr
    put_u64(&mut image, 88, USER_ENTRY as u64); // p_paddr
    put_u64(&mut image, 96, (USER_CODE.len() * 4) as u64); // p_filesz
    put_u64(&mut image, 104, SEGMENT_MEMSZ as u64); // p_memsz
    put_u64(&mut image, 112, 1); // p_align

    let mut index = 0;
    while index < USER_CODE.len() {
        put_u32(&mut image, CODE_OFFSET + index * 4, USER_CODE[index]);
        index += 1;
    }
    image
}

const USER_ELF_IMAGE: [u8; IMAGE_SIZE] = build_user_elf();

pub static USER_ELF: &[u8] = &USER_ELF_IMAGE;
