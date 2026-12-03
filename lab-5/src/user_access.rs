pub fn copy_from_user(_user_addr: usize, _dst: &mut [u8]) -> Result<(), &'static str> {
    // TODO(task 2): 逐页检查 U|R 并复制。
    Err("not implemented")
}

pub fn copy_to_user(_user_addr: usize, _src: &[u8]) -> Result<(), &'static str> {
    // TODO(task 2): 逐页检查 U|W 并复制。
    Err("not implemented")
}

pub fn copy_string_from_user(
    _user_addr: usize,
    _dst: &mut [u8],
) -> Result<usize, &'static str> {
    // TODO(task 2): 复制到 NUL 或上限，拒绝未终止字符串。
    Err("not implemented")
}
