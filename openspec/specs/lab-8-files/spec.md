# Lab 8 inode、目录与绝对路径规格

## Purpose

在 Lab 7 的真实 VirtIO 块设备、超级块、位图和块缓冲上，建立可持久化的文件、目录和绝对路径查找。

## Requirements

### Requirement: 初始镜像包含根目录和示例文件
镜像生成器 MUST 建立编号为 0 的根目录 inode、`.`、`..`、`ABCD.txt` 和 `abcd.txt` 四个目录项，并正确标记已占用的 inode 和数据块。
#### Scenario: 生成新镜像并挂载
- **WHEN** 执行 `make disk` 并在 QEMU 中打开镜像
- **THEN** 根目录和两个大小写不同的示例文件可经磁盘重新读取，`.` 和 `..` 均指向 inode 0

### Requirement: inode 块索引覆盖三个层级
磁盘 inode MUST 使用 10 个直接索引、2 个一级间接索引和 1 个二级间接索引，并支持按偏移跨块读写和释放数据块及索引块。
#### Scenario: 写入跨越两处索引边界
- **WHEN** 文件写入横跨直接区末端与一级区起点，以及一级区末端与二级区起点
- **THEN** 写入内容可逐字节读回，未写入的空洞读为零，最终删除时已分配块可被回收

### Requirement: inode 引用与链接分别计数
实现 MUST 区分内存句柄引用数与磁盘目录链接数，并在两者都为零时释放 inode 及其全部块。
#### Scenario: 延迟回收
- **WHEN** 创建 inode、复制句柄、逐次归还且没有目录链接
- **THEN** 首次归还不回收资源，最后一个句柄归还后 inode 位图恢复原值

### Requirement: 目录项支持查找、插入和删除
目录 MUST 使用固定长度目录项存储名称到 inode 编号的映射，拒绝重名，并在删除时更新链接数。
#### Scenario: 创建并删除根目录项
- **WHEN** 在根目录中创建新文件、再次使用同名、删除该目录项
- **THEN** 首次创建可查找，重名创建失败，删除后不可查找且无引用的 inode 被回收

### Requirement: 绝对路径逐级查找
路径解析 MUST 从根目录开始处理绝对路径，并验证每个中间分量是目录。
#### Scenario: 连续斜线与非目录中间分量
- **WHEN** 查询 `/AAA/BBB`、`////ABCD.txt`、不存在的名称或 `/ABCD.txt/child`
- **THEN** 前两个路径可正确定位，后两个路径返回错误；相对路径不在本实验范围内

### Requirement: 双 hart 和重启验收
实验 MUST 在保留 Lab 6、Lab 7 回归输出的前提下，使用同一镜像连续启动两次双 hart QEMU 验证持久化。
#### Scenario: 干净构建后运行自动检查
- **WHEN** 执行 `make clean && make check`
- **THEN** 首次启动完成 inode、索引、目录和路径测试，第二次启动读取上次写入的内容，最终输出 `lab-8 check: PASS`
