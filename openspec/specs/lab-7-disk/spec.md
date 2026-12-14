# Lab 7 磁盘管理规格

## Purpose

在继承 Lab 6 的双 hart、分页内核上，以真实 VirtIO 块设备完成磁盘读写、缓存、超级块校验和两类位图分配。

## Requirements

### Requirement: 镜像布局可解析
镜像 MUST 包含合法超级块和互不重叠的五段磁盘布局。

#### Scenario: 新建镜像

- **WHEN** 运行镜像生成器创建新磁盘镜像
- **THEN** 镜像大小为 8211 × 4096 字节，第 0 块的 magic、块大小和五段范围均合法且无重叠

### Requirement: 磁盘请求经中断完成
内核 MUST 映射 VirtIO 寄存器、启用 PLIC 磁盘中断，并完成真实块读写。

#### Scenario: QEMU VirtIO 读写

- **WHEN** QEMU 挂载磁盘镜像并由内核读写磁盘块
- **THEN** `0x10001000` 已映射、PLIC IRQ 1 已启用，中断计数大于零且数据可重新读回

### Requirement: 块缓冲保持唯一性与引用约束
块缓冲 MUST 保证同一块只有一个缓存对象，并保护仍被引用的对象。

#### Scenario: 同块重复获取

- **WHEN** 同一块被重复获取、写入、归还和重新读取
- **THEN** 获取返回同一对象，已引用对象未被淘汰，归还后可复用且写回数据保持一致

### Requirement: 超级块与位图一致
文件系统 MUST 校验超级块并持久化 inode 与数据块位图的分配状态。

#### Scenario: 分配并释放资源

- **WHEN** 分配、释放 inode 编号和数据块号并重新读取镜像
- **THEN** 编号不越界、位图状态正确持久化且重复释放返回错误

### Requirement: 用户态能安全使用磁盘接口
内核 MUST 为用户程序提供 14–24 号磁盘系统调用，并安全复制用户缓冲区。

#### Scenario: 用户程序执行磁盘系统调用

- **WHEN** 用户程序申请、读写、归还或释放磁盘资源，并传入无效地址
- **THEN** 有效调用成功，无效地址返回错误且不导致内核越权访问

### Requirement: Lab 6 功能保持可用
Lab 7 MUST 保持 Lab 6 的进程与系统调用功能可用，并通过双 hart 自动验收。

#### Scenario: 双 hart 回归

- **WHEN** 执行 `make clean && make check`
- **THEN** 进程表、调度、fork、抢占、睡眠唤醒和 Lab 6 系统调用测试通过，最后输出 `lab-7 check: PASS`
