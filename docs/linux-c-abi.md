# Linux x86-64 固定签名 C ABI 验证

04-F1 用同一份 [C 测试库](../tools/linux_abi/probe.c) 对照 [C 客户端](../tools/linux_abi/client.c) 和 [JX 客户端](../tools/linux_abi/client.jx)。两个入口都使用 Linux x86-64 的 System V 调用约定。

验证开关 `c-abi-probe` 只开放两个固定符号。默认发行版没有 `std.abiProbe`，也拒绝外部链接选项。验证版可指定一个库文件，不能自定义符号、回调、裸指针或对象布局。

## 05-F1 静态和动态链接

在 Linux x86-64 上，验证版的 `jx build` 可为自研后端选择链接输入。省略选项时使用内置对象。VM、JIT 和 Rust 参考后端仍使用内置实现。

| 选项 | 构建时 | 运行时 |
| --- | --- | --- |
| `--link-static=probe.o` | 从 ELF64 目标文件按符号选取完整代码节，保留节内偏移和对齐 | 直接调用，运行时可移走原文件 |
| `--link-static=probe.a` | 扫描普通 GNU 归档中的 ELF 成员。两个符号可来自不同成员。同一代码节只写入一次 | 与单个目标文件相同，无动态加载器依赖 |
| `--link-shared=probe.so` | 核对共享库的动态符号和装载段，在 `DT_NEEDED` 中写入解析符号链接后的绝对路径 | 由 `/lib64/ld-linux-x86-64.so.2` 加载，依赖该路径的库及其依赖项 |

路径相对编译器的工作目录解析。只允许一个链接选项。仅导入、没有生成调用时不读取库，也不写入动态依赖。显式指定的文件必须提供全部被调用的符号。

**只使用可信库。** 编译器只读文件，不加载库。ELF 符号表不能证明 C 参数和返回类型符合下方接口。动态库的初始化代码会在程序启动时运行，原路径的库被替换后下次启动会使用新文件。

### 用同一份代码对照三种产物

在仓库根目录执行。需要 `cc`、GNU binutils 和上述加载器。每次使用新目录，避免覆盖已有产物。

```sh
out=$(mktemp -d)
cargo build --locked --offline --features c-abi-probe --target-dir "$out/build"
cc -O2 -fPIC -c tools/linux_abi/probe.c -o "$out/probe.o"
ar rcs "$out/probe.a" "$out/probe.o"
cc -shared "$out/probe.o" -o "$out/probe.so"
cc tools/linux_abi/client.c "$out/probe.a" -o "$out/reference"
"$out/reference" > "$out/expected"
for ext in o a so; do
    mode=static
    if [ "$ext" = so ]; then mode=shared; fi
    env -i PATH=/nonexistent "$out/build/debug/jx" build tools/linux_abi/client.jx \
        "--link-$mode=$out/probe.$ext" -o "$out/app-$ext"
    "$out/app-$ext" > "$out/actual-$ext"
    cmp "$out/expected" "$out/actual-$ext"
done
readelf -lW -d -rD "$out/app-so"
```

三次 `cmp` 都应无输出。构建时加 `--trust-report=FILE` 可另存所用输入、归档成员和 `DT_NEEDED`，见[构建记录](manual.md#构建记录开发版)。动态产物每个被调用的符号各有一项 `R_X86_64_GLOB_DAT`。加载器在入口运行前填充 GOT，随后通过 `GNU_RELRO` 将该页设为只读。JX 可写数据另占独立段。

### 输入限制和诊断

- 接受不超过 32 MiB 的普通文件。要求小端 Linux x86-64 ELF64、可读节表和符号表。仅绑定大小非零的全局函数，接受默认或受保护可见性。
- 静态输入须为 `ET_REL` 或普通归档。被选中的代码节必须可执行、只读且无需重定位，对齐最多 4096 字节。不支持薄归档或依赖其他节的代码。
- 动态输入须为有 `PT_DYNAMIC` 的 `ET_DYN` 共享库。拒绝 PIE 可执行文件和解析后路径含 `$` 的库。使用默认导出，不提供版本选择、运行时查找接口或卸载操作。
- 缺少符号时报告调用所在文件、行列、符号名和输入路径。重复定义或不兼容输入会在发布前失败。已有输出保持不变。构建后缺少共享库时，由系统加载器在启动时报错。

## 本地复验

在 Linux x86-64 上使用仓库的 Rust 工具链、已安装的 `x86_64-unknown-linux-musl` 标准库、`cc` 和 GNU binutils。普通构建不需要为此安装 C 工具链。

```sh
cargo test --locked --offline --features c-abi-probe --test cli -- c_abi::
cargo test --locked --offline --target x86_64-unknown-linux-musl --features c-abi-probe --test cli -- c_abi::
cargo test --locked --offline --test cli -- c_abi::
```

前两条分别用本机默认宿主和 musl 宿主运行[固定接口测试](../tests/cli/c_abi.rs)和[链接测试](../tests/cli/linking.rs)。最后一条检查默认构建拒绝同名模块和外部链接选项。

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

这份验证覆盖文本的原始 UTF-8 字节和调用者提供的整数输出槽。任意二进制缓冲区、由 C 分配的返回值和通用 FFI 都留待后续设计。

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
