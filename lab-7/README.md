# Lab 7 起始覆盖层

将本目录内容覆盖到已通过验收的 Lab 6 工作副本。首次 `make build` 应通过；完成本实验之前，`make check` 不会报告 Lab 7 通过。

已提供的基础设施：

- `tools/mkfs.rs`、`src/layout.rs`、`src/block.rs`：镜像生成、超级块格式和块设备接口。
- `src/virtio.rs`：QEMU `virt` 的 legacy VirtIO-MMIO 单块读写驱动。
- `Makefile`、`scripts/check.sh`：镜像构建、双 hart QEMU 启动与最终检查。
- `user/src/main.rs`：保留 Lab 6 用户测试，并增加 Lab 7 系统调用测试。

学生需要实现块缓冲、位图文件系统、用户态磁盘系统调用和全局文件系统接入；还需建立 VirtIO MMIO 映射，给 PLIC 增加磁盘 IRQ，并在内核与用户 trap 中确认设备中断。`src/lib.rs` 初始只声明已提供的基础模块，完成缓冲与文件系统模块后再声明它们。

参考接口使用 14–24 号磁盘系统调用。磁盘 I/O 期间必须保持请求缓冲有效，不能持有自旋锁等待设备。块缓冲构造会占用较深的启动栈；两个 hart 的启动栈应扩大到每 hart 128 KiB。
