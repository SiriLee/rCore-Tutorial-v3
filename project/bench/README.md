# 系统调用开销基准

`syscall_bench.rs` 是 rCore ABI 的微基准：调用 500,000 次 `getpid(172)`，
用 `get_time(169)` 取前后毫秒数并打印 `BENCH_MS=`。

复现步骤：

```bash
cp project/bench/syscall_bench.rs user/src/bin/
make -C user build
project/scripts/pack-fs-img.sh
project/scripts/run-qemu.sh
# 在 rCore 命令行执行 syscall_bench
```

基线对比可用 `9c8ad8f4` 的 worktree 构建内核，再启动同一份 `fs.img`：
基线内核没有 6 参数入口和 ABI 分派。当前实测结果见
`project/evidence/2026-12-14-g42-bench-summary.log`。
