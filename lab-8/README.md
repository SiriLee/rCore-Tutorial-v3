# Lab 8　文件系统：inode、目录与路径

本目录是继承已验收 Lab 7 的 Lab 8 实现。磁盘格式、镜像生成器、每 hart 256 KiB
启动栈和验收入口来自课程 starter，文件层、目录层、路径解析和系统调用接入由本实验完成。

## 实现内容

- `src/ondisk.rs`：固定 64 字节磁盘 inode（10 个直接、2 个一级间接、1 个二级间接索引）
  与 32 字节目录项的编解码；不带锁、引用数或 Rust 指针。
- `src/file.rs`：三级块索引、按偏移跨块读写、稀疏区域读零、按需分配与清零；删除
  inode 时释放全部数据块和索引块。固定 16 槽 inode 缓存区分内存 `ref` 与磁盘
  `nlink`，最后一个句柄归还且链接为零时才回收。目录查找、插入、重名拒绝、删除，
  以及从 inode 0 逐级解析绝对路径和 `/AAA/BBB` 的父目录拆分。
- `src/lab8_test.rs`：在用户进程的 25 号系统调用上下文中执行根目录、inode 生命周期、
  块回收、两处索引边界、目录、绝对路径和缓存清空后读回的断言。
- `src/disk_syscall.rs`：全局文件层由 Lab 7 的睡眠锁串行保护；14–24 号磁盘调用保持
  原语义，25 号调用分派到文件层测试。
- `src/main.rs`：Lab 7 启动磁盘自检通过后把 `FileSystem` 包装为 `FileLayer` 并安装。
- `src/entry.S`：每 hart 启动栈扩大到 256 KiB，用于容纳文件层初始化时的临时对象。
- `src/syscall.rs`：系统调用分派范围扩展到 14–25。
- `tools/mkfs.rs`：生成带根目录、`.`、`..`、`ABCD.txt`、`abcd.txt` 的镜像，初始占用
  3 个 inode 和 3 个数据块。

## 验证

```bash
make clean && make check
```

`make check` 先重建 33,632,256 字节的镜像并启动双 hart QEMU，检查 Lab 6/7 回归以及：

```text
lab-8 mkfs root test: PASS
lab-8 inode lifecycle test: PASS
lab-8 block reclaim test: PASS
lab-8 direct-indirect test: PASS
lab-8 directory test: PASS
lab-8 absolute path test: PASS
lab-8 flush readback test: PASS
```

脚本随后**不重新执行 `make disk`**，对同一镜像第二次启动 QEMU，读取第一次写入的
`/small.txt`、`/large.bin` 和 `/AAA/BBB`，输出
`lab-8 reboot persistence test: PASS`，最后输出 `lab-8 check: PASS`。

宿主模块测试与规格校验：

```bash
cargo fmt --check
(cd user && cargo fmt --check)
cargo test --lib --target "$(rustc -vV | sed -n 's/^host: //p')"
(cd .. && openspec validate --all --strict --no-interactive)
```

完整实验说明和验收截图见仓库根目录的 `实验报告.md` 与 `实验记录.md`。
