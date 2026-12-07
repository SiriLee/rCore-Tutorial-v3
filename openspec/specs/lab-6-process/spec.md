# Lab 6 进程调度与生命周期规格

## Purpose

本实验把单用户进程扩展为固定容量多进程系统，实现循环扫描调度、时钟抢占、父子进程生命周期、条件睡眠和睡眠锁。

## Requirements

### Requirement: 进程槽位和 PID 唯一
系统 MUST 在进程锁保护下申请和释放固定进程槽位，所有活动进程 MUST 具有唯一非零 PID。
#### Scenario: 并发申请全部槽位
- **WHEN** 两个 hart 并发申请进程槽位直至进程表已满
- **THEN** 每个槽位只返回一次、PID 互不重复且下一次申请失败
#### Scenario: 回收 Zombie
- **WHEN** 父进程成功等待并回收 Zombie 子进程
- **THEN** 子进程的页表、数据帧和 mmap 节点全部释放且槽位恢复 Unused

### Requirement: 循环扫描调度保持状态一致
调度器 MUST 只选择 Runnable 进程，并通过每 hart 独立的调度器上下文完成切换。
#### Scenario: 主动让出
- **WHEN** Running 进程调用 yield
- **THEN** 它先变为 Runnable、切回当前 hart 的调度器并可在后续扫描中再次运行
#### Scenario: 用户态时钟抢占
- **WHEN** 用户进程收到时钟中断
- **THEN** 内核完成 tick 更新后让出 CPU，其他 Runnable 进程能够继续执行

### Requirement: fork 完整复制父进程
fork MUST 深复制父进程用户地址空间和上下文，并在完整初始化之后发布子进程。
#### Scenario: fork 成功
- **WHEN** 父进程调用 fork 且资源充足
- **THEN** 父进程得到子 PID、子进程得到 0，父子私有页内容相同而 PPN 不同
#### Scenario: fork 中途失败
- **WHEN** 子地址空间复制过程中资源不足
- **THEN** 已创建资源全部回滚、子槽位恢复 Unused 且父进程保持不变

### Requirement: exit 和 wait 完成延迟回收
退出进程 MUST 进入 Zombie，且只能由父进程成功取得退出状态后完成最终回收。
#### Scenario: 父进程等待退出
- **WHEN** 子进程以 1234 退出且父进程调用 wait
- **THEN** 父进程得到子 PID 和退出码 1234，子槽位最终恢复 Unused
#### Scenario: 父进程先退出
- **WHEN** 一个仍有活动子进程的非根进程退出
- **THEN** 这些子进程被重新指定给根进程并仍可被回收

### Requirement: 睡眠唤醒不丢失事件
sleep MUST 原子完成登记等待条件、释放条件锁和切换，wakeup MUST 只唤醒相同通道的进程。
#### Scenario: 条件变化与睡眠并发
- **WHEN** 唤醒与进程准备睡眠的操作交错发生
- **THEN** 进程要么观察到条件已满足，要么进入 Sleeping 后被唤醒，不会永久阻塞
#### Scenario: 睡眠锁竞争
- **WHEN** 多个进程反复竞争同一睡眠锁
- **THEN** 同时最多一个进程进入临界区且等待者不忙等

### Requirement: 自动验收可重复
项目 MUST 提供格式、反汇编、OpenSpec 和双 hart QEMU 检查。
#### Scenario: 干净验收
- **WHEN** 执行 `make clean && make check`
- **THEN** 所有 Lab 6 测试通过并输出 `lab-6 check: PASS`
