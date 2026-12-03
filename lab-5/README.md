# Lab 5 starter

本目录是安装在已完成 Lab 4 工程上的增量覆盖层：

    cp -R lab-4 lab-5
    cp -R "$OSLAB_MATERIALS/starter/." lab-5/

覆盖层提供系统调用、用户复制、用户虚拟内存和 mmap 的 Rust 骨架、独立的用户测试工程，
以及自动检查脚本。`make build` 先构建 `user/`，再通过 `src/user_image.rs` 将用户 ELF 嵌入内核。
Lab 4 的进程、页表、trap、时钟和 UART 实现继续使用。

刚安装时 TODO 会使最终检查失败，这是预期起点。完成 lab-5.md 的任务 1.3–7 后，
`rg -n TODO src user/src` 应无输出，`make check` 应以 `lab-5 check: PASS` 结束。
