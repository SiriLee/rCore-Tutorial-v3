# Lab 7　块设备与磁盘空间管理

本目录是继承已验收 Lab 6 的 Lab 7 实现，磁盘格式、VirtIO 驱动、镜像生成器和验收入口来自
课程 starter，块缓冲、位图文件系统和系统调用接入由本实验完成。

## 实现内容

- `src/buffer.rs`：8 槽块缓冲，active/inactive LRU、引用保护、唯一映射、复用重新读盘、
  显式写回和非活跃页回收。
- `src/fs.rs`：超级块校验、inode 位图与数据块位图的跨块分配/释放、绝对块号换算与持久化。
- `src/disk_syscall.rs`：14–24 号磁盘系统调用，全局文件系统由睡眠锁串行化，用户缓冲区经
  `copy_to_user` / `copy_from_user`。
- `src/virtio.rs` + `src/plic.rs` + `src/trap*.rs`：VirtIO-MMIO 寄存器页、PLIC IRQ 1、
  内核/用户 trap 的设备中断确认。
- `src/main.rs`：启动磁盘自检与超级块/位图/缓存/中断输出，安装文件系统后再创建 root。
- `src/entry.S`：每 hart 启动栈扩大到 128 KiB。
- `src/process.rs`：堆起点按页对齐，避免首次堆写落入 ELF 只读段最后一页。

## 验证

```bash
make clean && make check
```

成功时 QEMU 输出 `lab-7 layout`、`lab-7 bitmap test`、`lab-7 buffer read-write test`、
`lab-7 virtio irq test`、`lab-7 bitmap allocation test`、`lab-7 persistent read-write test`、
`lab-7 buffer cache test`、`lab-7 user syscall test`，脚本最后输出 `lab-7 check: PASS`。

宿主模块测试与规格校验：

```bash
cargo test --lib --target "$(rustc -vV | sed -n 's/^host: //p')"
(cd .. && openspec validate --all --strict --no-interactive)
```

完整实验说明和验收截图见仓库根目录的 `实验报告.md` 与 `实验记录.md` 第 17–18 章。
