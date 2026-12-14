# rCore 课程项目：Linux 系统调用兼容层

让 rCore 能直接运行**未经修改的** RISC-V Linux 静态程序。

- 提交件：[`docs/proposal.md`](docs/proposal.md)
- 内部技术文档：[`docs/feasibility.md`](docs/feasibility.md)（可行性验证的实测过程与结论，不随提案提交）
- 需求规格：`openspec/changes/add-linux-syscall-compat/`
- 基线：`rCore-Tutorial-v3`，分支 `oslab-2026-base`，commit `c91bd3752b53ff48555aef4e3c7b8d5ddc8ee6e1`

## 目录说明

| 路径 | 内容 |
| --- | --- |
| `docs/` | 文档：提案、可行性验证报告，以及后续的设计说明 |
| `programs/` | Linux 侧测试程序的源码（Rust，交叉编译为静态 musl 程序） |
| `scripts/` | 构建、注入镜像、启动模拟器的脚本 |
| `evidence/` | 运行日志与对比数据，作为验收证据 |
| `third_party/` | 外部程序（如 busybox）的获取说明，**二进制不入库** |
| `build/` | 编译产物，由脚本生成，**不入库** |

内核改动**不在**本目录：程序装载、系统调用入口与兼容层等改动直接位于 `os/`、`easy-fs/` 等上游目录，由 git 在项目分支上跟踪。

## 快速开始

```bash
rustup target add riscv64gc-unknown-linux-musl   # 一次性

project/scripts/build-programs.sh    # 编译 Linux 侧测试程序
project/scripts/pack-fs-img.sh       # 构建内核并把测试程序注入文件系统镜像
project/scripts/run-qemu.sh          # 启动 QEMU（退出：Ctrl-A 后按 X）
```

进入 rCore 命令行后执行 `min_raw` 或 `min_std` 即可。

## 当前状态

- 可行性验证**已完成**：三个拦路问题均已定位（见 `docs/feasibility.md`）。
- 2026-12-03：装载器已按 ELF 段的页内偏移放置各段；`min_raw` 在 QEMU 中打印预期字符串并正常退出，不再触发非法指令。证据见 `evidence/2026-12-03-minraw-ok.log`；`hello_world`、`cmdline_args`、`filetest_simple` 回归通过（`evidence/2026-12-03-regression-smoke.log`）。
- 2026-12-13：完成 Linux 进程模式：镜像中的 `.linux-abi` 清单决定 ABI；系统调用入口支持 6 个参数；按 Linux 约定构造 `argc/argv/envp/auxv` 启动栈；补齐启动所需的 `brk`、匿名 `mmap`、`set_tid_address` 和最小信号调用。`min_std hello world` 输出 `[B] argv = ["min_std", "hello", "world"]`；`min_eno` 收到 `-ENOSYS` 后内核继续运行。证据见 `evidence/2026-12-13-m2-*.log`。日志中的 `[linux]` 行是临时系统调用轨迹。
- 2026-12-14：完成文件类调用：easy-fs 暴露文件大小/类型与目录项；`openat` 支持 Linux `O_*` 转换和根目录；`lseek`、`fstat`、`newfstatat`、`getdents64`、`writev` 可用。`min_file` 完成创建、写入、定位、读回、`fstat` 类型/大小检查和目录枚举。证据见 `evidence/2026-12-14-g3-*.log`。
- 2026-12-14：完成进程类调用与真实程序：`clone`/`execve`/`wait4`/`exit_group` 可用，`min_proc` 验证子进程回收；装载器支持 static-pie（ET_DYN）的非零 load bias；Alpine busybox 1.38.0-r9（riscv64 static-pie）的 `echo`、`cat /filex`、`ls /` 全部运行，`ls /` 的 66 个目录项与主机同版本 busybox 逐行一致。证据见 `evidence/2026-12-14-g4-*.log`。
- 2026-12-14：完成性能与交付校验。500,000 次 `getpid` 的密集用例中，当前内核中位数 3782ms、基线 3792ms（-0.26%，满足 <5%）；`openspec validate --strict --changes` 通过。证据见 `evidence/2026-12-14-g42-bench-summary.log` 与 `evidence/2026-12-14-openspec-validate.log`。OpenSpec 任务 17/17 完成。
