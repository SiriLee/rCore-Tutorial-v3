# Lab 6 starter

本目录是安装在已完成 Lab 5 工程上的增量覆盖层：

    cp -R lab-5 lab-6
    cp -R "$OSLAB_MATERIALS/starter/." lab-6/

覆盖层提供进程表、调度器、睡眠锁的 Rust 骨架、可独立构建的 `no_std` 用户测试程序和自动
检查脚本。Lab 5 的地址空间、系统调用、trap、时钟和自旋锁实现继续使用。

刚安装时 TODO 会使最终检查失败，这是预期起点。完成 `lab-6.md` 的任务 2～7 后，
`rg -n TODO src user/src` 应无输出，`make check` 应以 `lab-6 check: PASS` 结束。
