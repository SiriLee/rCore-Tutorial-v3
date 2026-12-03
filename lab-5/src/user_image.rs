// make user 先构建独立的用户态 ELF，再由内核编译阶段嵌入。
const USER_ELF_BYTES: &[u8] =
    include_bytes!("../user/target/riscv64gc-unknown-none-elf/release/lab5-user");

pub static USER_ELF: &[u8] = USER_ELF_BYTES;
