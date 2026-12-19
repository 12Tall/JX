# 离线寄存器采集与快照

开发版 Linux x86-64 VM 可以模拟一次保持寄存器读取，记录事件，再把读数压缩为可复核的 SQLite 快照。两个示例均在内存中运行，不开端口，也不向设备发送指令。

```sh
jx run examples/registers.jx
jx run examples/industrial.jx
```

[采集示例](../examples/registers.jx)只需要 JX。它用事务号 42 读取站号 17 的地址 107 至 109，输出读数和一条事件。

```text
[555, 0, 100]
{"level":"info","event":"registers.read","unit":17,"count":3}
```

[快照示例](../examples/industrial.jx)还需要系统 Python。先对数据库字节求摘要，再压缩和解压。只有摘要相同才打开恢复出的数据库，输出读数及核验事件。

```text
[555, 0, 100]
{"level":"info","event":"snapshot.checked","unit":17,"count":3}
```

## 如何选择接口

| 场景和模块 | 依赖 | 交叉验证 | 每次调用的限制 |
| --- | --- | --- | --- |
| 读模拟设备 `std.device` | VM | 独立生成的请求、返回值与原始记录对照 | 1 至 4096 个连续的 16 位寄存器 |
| 编解码 `std.modbus` | VM | Node Buffer 按大端序生成请求和响应，逐字节比较 | 功能码 03，每次 1 至 125 个值，响应最多 259 字节 |
| 记录事件 `std.log` | VM | 用 Node 解析每行 JSON 并核对四个字段 | 事件名 1 至 64 个 UTF-8 字节，数量 0 至 4096 |
| 复核内容 `std.crypto` | Python hashlib | 空串、abc、UTF-8 及 sha256sum 对照 | 输入最多 1 MiB，输出 64 个小写十六进制字符 |
| 压缩与还原 `std.compress` | Python zlib | 与系统 gzip 双向互读，检查校验和及超限拒绝 | 原文最多 256 KiB，压缩流最多 257 KiB |
| 交换快照 `std.db` | Python sqlite3 | Node SQLite 双向读写文件，核对表结构与各行 | 镜像最多 256 KiB，单表、单站、最多 4096 行 |

字节数组的每项为 0 至 255 的 `i32`。站号取相同范围。事务号、地址和寄存器值为 0 至 65535 的 `i32`，地址从零起算，末地址不能回绕。

### 读数与事件

- `registerBank(unit, first, values)` 复制初始值并返回只读设备。别名指向同一设备，打印时只显示 `<register bank>`。
- `bankInfo(bank)` 返回包含 `unit`、`first` 和 `count` 的对象。`readRegisters(bank, start, count)` 按绝对地址读取，返回独立数组。
- `readHoldingRequest(tx, unit, start, count)` 返回 12 字节请求。`exchange(bank, request)` 在本地处理请求，地址不在设备范围内时返回异常码 02。
- `decodeHoldingResponse(request, reply)` 校验事务号、站号、协议、长度、功能码和字节数。异常响应中的 01 至 04 分别报告功能、地址、值和设备故障。
- `logLine(level, event, unit, count)` 返回单行 JSON 字符串。用 `print` 添加换行。级别限 `info`、`warn` 和 `error`。

事件名仅允许字母、数字、下划线、点和短横线。使用固定事件名，避免放入样本值和敏感信息。接口不会自动写入文件。

帧格式依据 [Modbus 应用协议 §6.3][fc03] 和 [TCP 消息指南的 MBAP 头][mbap]。本批只验证完整帧，未验证网络分包、串口、实机时序或写操作。

### 快照约定

`sqliteSnapshot(bank)` 返回 SQLite 镜像字节。`openSnapshot(bytes)` 返回新的只读设备。两者都不接收路径或任意 SQL。对端可按以下结构创建普通表。

```sql
CREATE TABLE registers(
    unit INTEGER NOT NULL,
    address INTEGER PRIMARY KEY,
    value INTEGER NOT NULL
)
```

使用完整、非 WAL 的单文件镜像。库内只保留这张表，列顺序和类型如上。每行必须包含三个整数，按地址排序后必须连续且站号一致。空表、视图、额外索引、快速检查失败或截断数据会被拒绝。

只打开来源可信的快照。实现启用只读查询、关闭可信模式并执行快速检查。解析器仍需处理输入字节，部署时请参阅 [SQLite 的输入处理建议][sqlite-safety]。

`gzip(bytes)` 生成一个 gzip 成员。`gunzip(bytes, limit)` 要求明确指定 0 至 262144 的输出字节上限。超限、截断、校验错误、拼接成员和尾随字节都会报错，无部分结果。

`sha256(data)` 接受字符串或字节数组，字符串按 UTF-8 计算。摘要只用于比较字节内容，不能确认发送者身份，也不提供加密或签名。

## 部署与复验

后三个模块每次同步启动一个系统进程。

完整示例及完整 CLI 测试需在 `/usr/bin/python3` 提供 Python 3.11+、[hashlib][hashlib]、[zlib][zlib] 和 [sqlite3][sqlite]。

SQLite 需达到 3.37 并提供 `serialize`、`deserialize` 和 `setlimit`。

本机使用 Python 3.13.5、SQLite 3.46.1 和 zlib 1.3.1。对端为 Node.js 26.13.1 内置的 SQLite 3.54.1。

辅助程序内嵌在 JX 中。启动时清空环境，使用 `-I -S -B`，通过管道传输内容。资源限制为每次 5 秒等待、3 秒 CPU、128 MiB 地址空间，禁止写普通文件和生成核心转储。

以上限制只作用于辅助进程。VM 数组本身也占内存，宿主与子进程的总占用没有统一上限。这套机制不提供不可信代码隔离。缺少依赖、超时、非法输入或超限均报告运行时错误。

`--jit-hot` 仍由 VM 执行这些调用。两种 AOT 后端在构建时拒绝这些模块。静态链接的 musl 版 JX 也需单独准备上述可选依赖。

在仓库根目录运行以下命令。独立对照另需 Node.js 26、gzip 和 sha256sum。脚本在临时目录中读写测试数据，结束后清理。

```sh
cargo test --locked --offline --bin jx --test cli -- industrial::
node tools/industrial_reference.mjs target/debug/jx
```

[CLI 测试](../tests/cli/industrial.rs)覆盖错误帧、日志换行、无效快照、超限和后端诊断。

[独立对照](../tools/industrial_reference.mjs)涵盖 1、3、125 个寄存器和 256 KiB 解压边界。

本机 musl release 各启动 7 次，采集与完整示例耗时中位数分别为 3.24 和 362.74 毫秒。完整示例同步启动 6 次 Python，不适合直接放入实时采集循环。

另用 GNU time 各运行 7 次，最大 RSS 分别为 3348 和 13796 KiB。该指标取进程峰值，不累加父子进程。两组测量都在回归期间进行，仅作本机参考。

后续实机接入需单独验证传输超时、断线恢复和设备地址映射。通用数据库、连接池、身份认证与硬件控制另行规划。

[fc03]: https://www.modbus.org/docs/Modbus_Application_Protocol_V1_1b3.pdf#page=15
[mbap]: https://www.modbus.org/docs/Modbus_Messaging_Implementation_Guide_V1_0b.pdf#page=5
[hashlib]: https://docs.python.org/3/library/hashlib.html
[zlib]: https://docs.python.org/3/library/zlib.html#zlib.Decompress.decompress
[sqlite]: https://docs.python.org/3/library/sqlite3.html#sqlite3.Connection.serialize
[sqlite-safety]: https://www.sqlite.org/security.html
