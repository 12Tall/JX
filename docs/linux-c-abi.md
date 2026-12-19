# Linux x86-64 固定签名 C ABI 验证

04-F1 用同一份 [C 测试库](../tools/linux_abi/probe.c) 对照 [C 客户端](../tools/linux_abi/client.c) 和 [JX 客户端](../tools/linux_abi/client.jx)。两个入口都使用 Linux x86-64 的 System V 调用约定。

验证开关 `c-abi-probe` 只开放两个固定符号。默认发行版没有 `std.abiProbe`。不接受用户提供的库路径、符号、回调、裸指针或对象布局。

## 本地复验

在 Linux x86-64 上使用仓库的 Rust 工具链、已安装的 `x86_64-unknown-linux-musl` 标准库、`cc` 和 GNU binutils。普通构建不需要为此安装 C 工具链。

```sh
cargo test --locked --offline --features c-abi-probe --test cli -- c_abi::
cargo test --locked --offline --target x86_64-unknown-linux-musl --features c-abi-probe --test cli -- c_abi::
cargo test --locked --offline --test cli -- c_abi::
```

前两条分别用本机默认宿主和 musl 宿主运行五项专项测试。最后一条检查关闭验证开关后，文件系统里的同名文件也无法代替被禁用的标准模块。

[构建脚本](../build.rs)只在启用开关时编译测试库。它检查对象没有重定位，并用 `nm` 核对每个符号从对应代码段的零偏移开始、大小等于整段。检查失败时停止构建。

| 执行方式 | 调用路径与范围 |
| --- | --- |
| C 对照程序 | `cc` 编译独立客户端，链接同一份 `probe.o` 组成的静态库。额外断言失败时输出槽未被改写 |
| JX VM | Rust 包装函数通过 `extern "C"` 直接调用静态库。检查类型和参数数量后才进入 C |
| `run --jit` | 在启用 JIT 的 VM 中复跑。外部调用仍由 VM 分派，未验证 JIT 生成原生外部调用 |
| 默认 JX ELF | 从同一对象中提取两个无重定位的函数。调用点保存 JX 寄存器、按 16 字节对齐栈、传入 SysV 参数，返回后恢复现场。生成 ELF 时测试进程的 PATH 为空目录 |
| Rust 严格 AOT | 在临时构建目录写入随验证版编译器内嵌的同一份目标文件，交由 rustc 静态链接。构建完成后清理临时文件 |
| Windows x64、Linux AArch64、裸机 virt | 测试程序无法编译到这些目标，测试核对诊断和产物未发布。已有 [Win64 调用测试](target-platforms.md) 另行验证 |

## 固定接口

[头文件](../tools/linux_abi/probe.h)声明两种签名。JX 导入 `mix` 和 `byteSum` 时可使用别名，调用只接受位置参数。

```c
int64_t jx_probe_mix(int32_t left, int64_t base, int32_t right);
int32_t jx_probe_sum(const uint8_t *bytes, size_t available, int32_t length, int64_t *out);
```

- `mix(left, base, right)` 返回 `i64`。按位组合左值、中间的完整 64 位值和右值乘以 2 的 32 次方的结果。覆盖负数、符号扩展和整数上下界。
- `byteSum(text, length)` 对 UTF-8 前 length 个字节求和。长度单位是字节，可停在多字节字符中间。调用者从实际存储取得 available，独立传入请求长度。
- 文本在调用期间只读借用。空文本传空指针和零长度。调用方拥有输入和输出槽，C 不分配、不保留、不释放。C 返回成功后才读取输出槽。
- C 的状态和结果是两个独立值。JX 包装利用合法总和非负的性质，成功返回总和，失败返回符号扩展后的负状态码。

| C 状态 | 含义 | 验证 |
| --- | --- | --- |
| 0 | 成功 | 空文本与零长度均得 0。含零字节的 9 字节样本取前 3 字节得 295，取全部得 1341 |
| -1 | 请求长度为负 | 输出槽保持原值 |
| -2 | 请求长度超过可用字节 | 包括请求 `2147483647` 字节，输出槽保持原值 |
| -3 | 缺少输出指针，或正长度缺少输入指针 | 仅 C 客户端直接构造。JX 不提供指针参数 |

大缓冲区用 4,194,304 个“梨”组成 12 MiB 的 UTF-8 数据。完整求和得到 2,348,810,240，超过有符号 32 位上限。多请求一个字节返回 -2。C 客户端自行分配和释放缓冲区。

这份验证覆盖文本的原始 UTF-8 字节和调用者提供的整数输出槽。任意二进制缓冲区、由 C 分配的返回值、动态加载和通用 FFI 都留待后续设计。

## 04 阶段综合示例

[通道报告](../tools/linux_abi/report.jx)将 JSON 读入结构体数组。闭包记录调用次数并调用 C 函数，按通道将有效总和写入 `Map<string, i64>`，把失败状态放入 `Vector<i32>`。

```sh
cargo run --locked --offline --features c-abi-probe -- run tools/linux_abi/report.jx
```

第四条样本请求读取两个字节，实际只有一个。输出保留该错误，不会从通道 b 的总和中减去 2。最后一行是调用次数。

```text
{"channels":["a","b"],"sums":[625,716],"errors":[-2]}
4
```

该示例使用 VM 的动态 JSON。单独核对两个 AOT 后端时，请使用上面的 JX 客户端。
