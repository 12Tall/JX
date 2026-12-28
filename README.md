<div align="center">
  <img src="assets/icons/jx-mascot-cute.svg" alt="JX 吉祥物：系着薄荷绿 JX 围巾的小四不像" width="220" />

# JX

**三面合围，一侧留白 · Three Sides Enclosed, One Open**

</div>

JX 是一门独立的编程语言，面向系统工具、并发服务和计算任务。它以 JavaScript 的常用写法为起点，按需保留、裁剪和扩展，并借鉴其他语言的类型、错误处理与资源管理机制。目标是用同一套运行时执行动态脚本，把能静态确定的代码编译为原生机器码。

> **MVP · Linux x86-64**：当前源码只接受 `.jx` 源文件，可用交互式 REPL，并把静态子集编译为独立的 Linux 可执行文件。完整兼容 ECMAScript 或 Node.js 不是设计目标。

**[v0.15.0](https://github.com/12Tall/JX/releases/tag/v0.15.0)**　[REPL](docs/manual.md#2-repl) 和[编辑器](docs/manual.md#jx-lsp)显示标准库的参数、说明和示例，并标出当前参数。编辑器补全时自动加入 `import`，REPL 和 `jx check` 为写错的名称给出建议。

[泛型栈示例](examples/generic_stack.jx)用同一份类定义存放页码和编辑记录。可从 `Stack([3, 7])` 推断元素类型，空栈写作 `Stack<i32>([])`。详见[泛型类](docs/manual.md#泛型类开发版)。

[账户示例](examples/closures.jx)用两个闭包分别存款和取款，同一个账户共享余额。可把闭包或具名函数交给同一个回调参数。详见[函数值与闭包](docs/manual.md#函数值与闭包开发版)。

[集合示例](examples/collections.jx)用队列逐个取出水果名，用映射计数、集合去重，再用栈倒序列出首次出现的名字。详见 [std.collections](docs/manual.md#stdcollections开发版)。

`Map` 和 `Set` 现在使用哈希索引，也可导入为 `HashMap` 和 `HashSet`。[路线示例](examples/vector.jx)展示了 `Vector<T>` 的容量预留、按位置插入和删除。

v0.4.0 可从 `.proto` 导入消息并生成编解码函数。运行 `jx run examples/protobuf/main.jx` 查看[线路示例](examples/protobuf/main.jx)。支持范围和新旧定义检查见 [Protobuf 手册](docs/manual.md#protobuf开发版)。

v0.4.0 已移除 `undefined`。函数自然结束、空返回和读取动态对象缺失属性都得到 `null`。用 `JSON.has(obj, key)` 判断键是否存在。

开发版 Linux x86-64 的默认 `jx build` 已支持 `JSON.parse`、`JSON.has` 和 `JSON.stringify`。独立 ELF 能读取运行时文本、按键更新对象，并将结果写回 JSON。

[命令行示例](examples/json_encode.jx)将运行时参数编码为 JSON。[线路示例](examples/json.jx)把 JSON 读入含结构体数组的记录，添加站点后再输出。详见 [JSON 手册](docs/manual.md#json开发版)。

Linux x86-64 的[固定签名 C ABI 验证](docs/linux-c-abi.md)用同一份 C 测试库对照 VM 和两个编译后端。[通道报告](tools/linux_abi/report.jx)串联 JSON、闭包、集合和 C 调用。仅在构建时显式启用。

验证版的自研后端可从 `.o`、`.a` 静态链接这两个函数，也能在启动时加载指定的 `.so`。示例和依赖见[静态和动态链接](docs/linux-c-abi.md#05-f1-静态和动态链接)。

v0.4.0 可将同一个[采样程序](examples/cross_target.jx)交叉编译到 Linux AArch64 和 Windows x64。支持一维整数与布尔数组、具名对象和整数数学函数。详见[使用范围和容量](docs/manual.md#两个交叉目标共用的数组和对象开发版)。

v0.4.0 单线程 VM 协程支持[定时等待与非阻塞字节流](docs/manual.md#定时等待与非阻塞字节流开发版)。在 Linux x86-64 上运行 `printf A | jx run examples/async_bytes.jx --coroutines reader compute`，查看等待输入时计算任务如何继续执行。

v0.4.0 [`std.net`](docs/network.md) 支持 TCP、UDP、地址解析和明文 HTTP/1.1、WebSocket 客户端。运行 `jx run examples/network.jx --coroutines server client compute` 即可在本机验证 TCP 回环。

**[v0.3.0](https://github.com/12Tall/JX/releases/tag/v0.3.0)**　新增同步文件操作、命令行参数、文本与字节处理、基础数学和无符号范围检查。可用 JX 编写的[源码统计工具](docs/file-tools.md#03-e1-源码统计工具)验证从读取到生成报告的完整流程。

文件操作以 `const data, err = readText(path, limit)` 接收结果。先判断 `err == null` 再使用数据，失败时可按错误类别处理。见[操作手册](docs/manual.md#stdfs-限长文本读取)。

**v0.2.0 构建迁移**　`jx build` 默认直接生成 Linux x86-64 ELF，无需安装 Rust。脚本和 REPL 仍由 VM 执行。

```sh
jx build examples/answer.jx -o answer
./answer                           # JX 42
```

需要旧版构建方式时，使用 `jx build examples/answer.jx --backend=rust -o answer-rust`。已有脚本可保留 `--aot=strict`。详见[后端选择与迁移](docs/manual.md#7-严格-aot)和[验收记录](docs/v0.2.0-plan.md)。

自研后端支持[递归与互尾调用](examples/recursion.jx)、类与接口分派、[缓冲区所有权转移](examples/ownership.jx)和[单槽投递](examples/handoff.jx)。[后台任务](examples/workers.jx)支持[依赖等待](examples/waits.jx)与[区间读写](examples/mixed_ranges.jx)。

可运行[配送路线](examples/bench/routes.jx)、[组件车队](examples/bench/fleet.jx)与[递归树](examples/bench/tree.jx)。见[自研后端支持范围](docs/manual.md#标量-jit-和本机-elf)。

**v0.1.11**：标量 JIT 和独立 ELF 支持[整数位运算、移位与余数](examples/scalar_bits.jx)。叶函数可用寄存器保存常用值，减少循环访存。见[计划与实测](docs/v0.1.11-plan.md)。

`jx --diagnostic=json run main.jx` 提供错误码、源码位置、原因、建议和复现步骤。`jx --diagnostic=json build main.jx -o app` 还会让生成的程序使用同一格式。见[排错与复现](docs/manual.md#编译与运行排错复现)。

**v0.1.10 新增**：标量 JIT 和独立 ELF 新增[普通循环、跳转与直接自尾调用](examples/control_flow.jx)。`--jit-hot=N` 在第 N 次符合条件的调用时生成机器码，`--jit` 仍立即编译。

```sh
jx run examples/scalar_loop.jx --jit-hot=2 --jit-stats  # compiled=1 calls=2 cold=1 declined=0 bytes=4096
jx run examples/control_flow.jx --jit --jit-stats        # 13、42；compiled=2 calls=2
jx build examples/control_flow.jx --backend=jx -o flow && ./flow
```

**v0.1.9 新增**：标量 JIT 和独立 ELF 支持[局部赋值与区间循环](examples/scalar_loop.jx)。JIT 代码页直接使用 Linux 系统调用，宿主仍含 musl。[隔离协程](examples/isolated.jx)只允许窃取尚未开始的入口，不迁移运行中的 VM 帧。

```sh
jx run examples/scalar_loop.jx --jit --jit-stats   # 45、0、0；compiled=1 calls=3
jx build examples/scalar_loop.jx --backend=jx -o total && ./total
jx run examples/isolated.jx --isolated=2 --task-stats count count report  # 45、45、done
```

**v0.1.8 实验功能**：同一套标量 IR 和 x86-64 机器码生成器支持 [JIT 与独立 ELF](examples/scalar.jx)。两条新路径都不调用外部编译器。另有[单线程 VM 协程](examples/coroutines.jx)，均须显式启用。见[手册](docs/manual.md)与[五项计划](docs/v0.1.8-plan.md)。

```sh
jx run examples/scalar.jx --jit --jit-stats       # stdout: 42；stderr: jit: compiled=2 calls=2
jx build examples/scalar.jx --backend=jx -o scalar
./scalar                                        # 42
jx run examples/coroutines.jx --coroutines producer consumer
```

**v0.1.7 新增**：计划任务复用执行线程，支持[只读扫描](examples/read_scan.jx)和[不相交区间的并行读写](examples/mixed_ranges.jx)。VM 和严格 AOT 自动检测 AVX2，不支持时使用标量计算。见[并发安全验收记录](docs/concurrency-audit.md)。

`jx update` 现在会刷新用户级 Bash 补全。从旧版本升级后可再运行一次 `jx update` 补装。常规基准扩展至 41 项，新增 C 原生对照和独立的区间并行专项。

## 快速开始

### 一键安装（Linux x86-64）

无需安装 Rust，下载官方验证的 musl 独立发布并安装至 `~/.local/bin/jx`：

```sh
curl -fsSL https://raw.githubusercontent.com/12Tall/JX/master/install.sh | bash
```

也可自定义安装目录或指定版本：

```sh
curl -fsSL https://raw.githubusercontent.com/12Tall/JX/master/install.sh | bash -s -- --dir ~/.local/bin
curl -fsSL https://raw.githubusercontent.com/12Tall/JX/master/install.sh | bash -s -- --version v0.1.1
```

### 编辑器支持

新版 Linux x86-64 安装包同时提供 `jx` 和 `jx-lsp`。后者是指向 `jx` 的相对链接，随主程序一起更新。安装脚本不会修改编辑器配置。

为 `.jx` 文件设置语言 ID `jx`，将 LSP 启动命令设为 `jx-lsp --stdio`。只复制了主程序时可用 `jx lsp --stdio`。用 `jx-lsp --version` 检查安装。

支持未保存文件诊断、名称和对象成员补全、自动导入标准库、参数提示、语义高亮、文档符号、悬浮文档、跳转定义、查找引用、重命名和格式化。参见[编辑器设置和 Neovim 示例](docs/manual.md#jx-lsp)。

### 从源码构建

需要 Rust 1.88+、Cargo、本机链接器和 musl 目标标准库。JX 不依赖第三方 Rust 包。若使用 rustup，首次安装目标后即可离线构建：

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --release --locked --offline --target x86_64-unknown-linux-musl
jx=./target/x86_64-unknown-linux-musl/release/jx

"$jx" examples/hello.jx             # 你好，世界！ 和 42
"$jx" run examples/answer.jx        # JX 42
"$jx" -e 'print(6 * 7)'             # 42
"$jx" examples/tail_loop.jx         # true：与 Node.js 运行同一份循环代码
"$jx" examples/tail.jx              # true：一百万次相互尾调用
"$jx" build examples/answer.jx -o target/answer --aot=strict
./target/answer                     # JX 42，无需安装 JX
```

执行 `"$jx"` 或 `"$jx" repl` 进入交互模式。支持多行函数；错误会报告行列号，已定义的变量在下一次输入时仍然可用。

```text
> let n: i32 = 21
> function twice(x: i32): i32 {
...     return x * 2;
... }
> twice(n)
42
> .exit
```

## 不运行程序，检查容器引用

从 v0.1.6 起可使用容器引用检查。`jx check` 读取入口与依赖，追踪多个名字是否指向同一个数组或对象；不会运行初始化、写回文件或生成可执行程序。

```sh
jx check examples/safety.jx --explain
jx run examples/safety.jx --check-safety
jx build examples/safety.jx --check-safety -o target/checked-demo
```

例如 `const a = [0]; const b = a; b[0] = a` 会同时指出写入位置和数组来源。检查器还可以跨模块追踪实时绑定、函数返回引用、部分方法调用和数组遍历。检查的是**如果执行到这里，写入是否会形成循环引用**，不是所有路径都会执行该语句。无法静态判断时仍保留运行时检查。默认执行和编译不启用此项；这也不是完整的并发借用检查器。详见[操作手册](docs/manual.md)。

[Rattle 与 JX 的对照研究](docs/rattle-jx.md)记录了四条执行路径中的越界异常差异、复现实验，以及借用检查和函数摘要的后续建议。

## 局部安全借用

```jx
{
    let x = 41
    const p = &x
    raw p[0]++
    print(x) // 42，p 已经用完
}
```

写入 `p[0]` 使这次借用独占；如果把 `print(x)` 移到递增之前，编译器会报告冲突。只读借用可以同时存在。对 `i32[]` 和 `[i32; N]`，可用 `&a[i]` 借用单个元素，也可用 `const p = &a[2..5]` 借用下标 2、3、4。`p.length` 是 3，`raw p[0]` 访问 `a[2]`。不重叠的区间可以分别写入；无法静态判断时按实际数组和范围检查。编译器会自动省去已证明多余的区间重叠和循环下标检查。见[相邻区间交换](examples/ranges.jx)。借用检查**始终启用**，与可选的容器成环检查分开。

小型函数可以接收借用，或返回调用者数组元素、数组区间、结构体 `i32` 字段的借用。用 `export fn add(p, n: i32) { raw p[0] += n }` 导出后，其他文件可按别名导入并调用。检查仍在调用处进行，不传递 C 地址，也不允许跨线程共享。见[交换元素](examples/borrows.jx)、[跨函数借用](examples/borrow_calls.jx)、[跨模块发货](examples/bench/dispatch/main.jx)和[手册](docs/manual.md)。

Linux 自举原生版与 JXB1 也支持[作用域借用子集](docs/selfhost.md#作用域借用与区间)，包括 `p.length`、相对下标检查、区间重叠和[跨轮借用与数组扩容检查](docs/selfhost.md#循环中的最后一次使用)。可运行[交换区间示例](examples/ranges.jx)。

两种自举后端都支持[动态标量与解构检查](docs/selfhost.md#动态标量与解构)，可通过别名导入借用辅助函数，并核对[结构体类型与字段冲突](docs/selfhost.md#字段借用和类型身份)。见[调用规则](docs/selfhost.md#跨模块借用与函数调用)和[跨模块发货示例](examples/bench/dispatch/main.jx)。

## 块级清理

```jx
{
    defer print("归还槽位")
    errdefer print("任务失败")
    print("执行任务")
}
```

正常退出时先打印「执行任务」，再打印「归还槽位」。如果任务出错，先执行后登记的 `errdefer`，再执行 `defer`。显式实参在登记时求值，调用推迟到退出当前块时。提前 `return`、`break` 或 `continue` 也会清理离开的块。见[槽位池示例](examples/cleanup.jx)和[操作手册](docs/manual.md)。

## 预览格式化与类型推断

从 v0.1.5 起可以使用 `jx fmt`。默认只预览，按原文件行列列出原因和修改前后内容。先在自己的 `.jx` 文件上查看差异，再决定是否写入：

```sh
jx fmt main.jx                        # 只预览排版及可省的分号
jx fmt main.jx --types                # 只看严格 AOT 推断，不执行程序
jx fmt main.jx --all                  # 一并预览安全纠错、旧写法迁移和类型提示
jx fmt main.jx --interactive --write  # 逐行选择后写入
```

`--fix` 清理解析器忽略的空语句；`--migrate` 缩写函数声明与严格比较。`struct` 转 `class` 可能新增构造入口，因此只提示。推断出的类型也不写回。详见[手册](docs/manual.md)。

## 更新 JX CLI

从 0.1.1 开始，手动安装的 Linux x86-64 版可以自更新。`v0.1.0` 不含这个命令，首次升级需从 [Releases](https://github.com/12Tall/JX/releases) 下载新版或从源码构建。

```sh
jx update --check    # 只请求最新稳定版的校验清单，不下载程序
jx update            # 有更高版本时才安装程序，同时刷新 Bash 补全
jx --version
```

普通 `jx update` 会用更新后的程序刷新用户级 Bash 补全；若已是最新版，也可用它补装缺失的脚本。旧版升级后未刷新时再执行一次。`--check` 不写文件。已加载旧补全的终端可运行 `source <(jx completions bash)`，无需改 `.bashrc`。

自更新需要 `curl`、`sha256sum` 和安装目录写权限。建议放在自己管理的目录（如 `~/.local/bin`），包管理器安装的副本请通过原渠道升级。普通脚本执行不需要这两个工具。

JX 通过 HTTPS 获取官方 Release 的 `SHA256SUMS`，按清单版本下载对应二进制。通过 SHA256、ELF 架构和 `--version` 检查后，才在同一文件系统内原子替换当前程序。软链接本身不变。清单和程序来自同一发布源，校验和不是独立签名。

## 从脚本到原生程序

下面两个函数都返回较大的值。第二个明确了参数和返回类型，v0.1.4 即可严格编译。v0.1.5 起也能从第一个函数的整数调用中推断类型。

```typescript
function larger(a, b) {
    return a > b ? a : b;
}

function largerInt(a: i32, b: i32): i32 {
    return a > b ? a : b;
}
```

[循环版奇偶判断](examples/loop.jx)可以直接执行，也可以用 `jx build examples/loop.jx -o target/loop` 编译：

```typescript
function even(n: i32): bool {
    let isEven = true;
    while (n > 0) {
        isEven = !isEven;
        n -= 1;
    }
    return isEven;
}

console.log(even(1000000));
```

### 逻辑短路和空值合并赋值（开发版）

`ready && send()` 只在 `ready` 为真时调用 `send()`。`cached || load()` 只在 `cached` 为假时调用 `load()`。逻辑运算要求布尔值。

`config.port ??= 80` 只在属性缺失或值为 `null` 时设置端口，已有的 `0` 会保留。见[示例](examples/logic.jx)和[求值规则](docs/manual.md#逻辑短路和空值合并赋值)。

`enabled &&= allowed()` 仅在当前值为真时调用并写入。`enabled ||= retry()` 仅在当前值为假时调用并写入。

### 可空标量（开发版）

`?i32` 可以保存整数或 `null`。直接用可空参数做加法会得到编译错误。先判空，或用 `??` 提供默认值。

```jx
fn next(value: ?i32): ?i32 {
    if value == null { return null }
    return value + 1
}
```

顶层函数省略返回类型时，JX 也能识别可能返回 `null` 的路径。经其他函数转发或用 `as` 改名导入后，调用方仍须判空。

回调接口的 `call` 返回 `?T` 时，调用结果也需要判空。用这些结果初始化数组后，读取元素时可以先保存为局部变量，也可以用 `??` 提供后备值。

见[基础示例](examples/nullable.jx)、[跨模块读数](examples/modules/nullable.jx)和[回调与数组](examples/nullable_reads.jx)。

[数组写入示例](examples/nullable_writes.jx)展示了别名和嵌套下标如何传递判空要求。向 `i32[]` 追加可空整数前，需要先判空或提供后备值。

[跨函数写入示例](examples/nullable_calls.jx)通过命名实参更新一行读数。调用前保存的数值仍可直接使用，调用后重新读取需要判空。

[无类型形参示例](examples/nullable_copy.jx)中，`copy(xs, 41)` 不增加判空要求。传入可空读数时，编辑器会提示你先处理空值再使用读数。

[收窄规则](docs/manual.md#可空标量)说明哪些判断可以消除判空要求。

### 可选链和空值合并（开发版）

`row?.user?.name ?? "guest"` 在用户或姓名缺失时返回 `"guest"`。`??` 只替换 `null`，会保留 `0`、`false` 和空字符串。

见[JSON 读取示例](examples/nullish.jx)和[求值规则](docs/manual.md#可选链和空值合并)。

### 剩余参数和调用展开（开发版）

`...` 在形参列表末尾收集剩余的位置参数，在调用处展开数组。下面的函数也可以接受零个参数。

```typescript
fn sum(...values: i32[]) {
    let total = 0
    for value in values { total += value }
    return total
}

const xs = [2, 3]
print(sum(), sum(1, ...xs, 4)) // 0 10
```

[可运行示例](examples/variadic.jx)展示了如何组合默认参数、JSON 数组和多次展开。详见[调用规则](docs/manual.md#函数剩余参数和调用展开)。

### 结构体与多文件模块

以下示例需要 JX `v0.1.3` 或更高版本。[geometry.jx](examples/modules/geometry.jx) 导出结构体 `Point`、构造函数 `point` 和计数器 `created`。[main.jx](examples/modules/main.jx) 通过相对路径导入它们，修改别名的字段，并读取最新计数：

```sh
"$jx" examples/modules/main.jx                       # 42 1 true
"$jx" build examples/modules/main.jx -o target/points
./target/points                                     # 42 1 true
```

当前源码在同一份 `.jx` 中支持动态对象字面量和具名 `struct`，可用 `fn` 或 `function` 声明函数。模块使用相对路径导入，拒绝循环依赖。详见[语法说明与操作手册](docs/manual.md)。

### 受管缓冲区

```typescript
import { buffer, borrowWrite, write, read, release, close, state } from "std.resource"
const b = buffer(1)
{
    const w = borrowWrite(b)
    defer release(w)
    write(w, 0, 42)
    print(close(b), state(b), read(w, 0)) // false closing 42
}
print(state(b)) // closed
```

`close` 立即停止新借用，但不会释放仍在使用的存储。`tryClose` 遇忙只返回 `false`，不发起关闭。允许多个读租约或一个独占写租约；复制租约不会增加借用次数，任一别名归还后其余别名都不能再读写。检查始终开启。这是同步内存缓冲区，不是文件句柄或跨线程共享接口。见[双读者示例](examples/resources.jx)和[手册](docs/manual.md)。

### 同步转移所有权

```typescript
import { buffer, transfer, close, state } from "std.resource"
fn publish(b) {
    defer close(b)
    return transfer(b)
}
const old = buffer(1)
const next = publish(old)
print(state(old), close(old), state(next)) // transferred false open
defer close(next)
```

`transfer` 只接受开放且没有租约的缓冲区。成功后存储不复制，所有旧别名同时失效，旧的 `defer close` 不会关闭新句柄。需要遇忙重试时用 `const next = tryTransfer(old)`：`next == old` 表示未转移。这里保证同一份存储只有一代有效句柄，不限制同代别名数量。见[写入、重试与交接示例](examples/ownership.jx)。

### 单槽投递与接收前取消

```typescript
import { buffer, state } from "std.resource"
import { slot, submit, pending, cancel, status } from "std.task"
const q = slot()
const b = buffer(1)
const t = submit(q, b)
print(status(t), state(b)) // queued transferred
print(cancel(t), pending(q), status(t)) // true false cancelled
```

`submit` 成功才交接所有权。满槽或资源仍被借用时，调用方保留原句柄，可稍后重试。`receive(q)` 和 `cancel(t)` 只能有一方取得这次投递；已失效的票据不能取消后来的资源。这是同步交接接口，不会启动后台任务。见[满槽重试示例](examples/handoff.jx)和[手册](docs/manual.md)。

### 后台前缀和与任务组

```typescript
import { buffer, borrowWrite, borrowRead, write, read, close } from "std.resource"
import { slot, submit, startScan, resultBuffer } from "std.task"

const q = slot()
const b = buffer(2)
write(borrowWrite(b), 0, 5)
write(borrowWrite(b), 1, -2)
submit(q, b)
parallel all {
    const w = startScan(q)
    const sums = resultBuffer(w)
    defer close(sums)
    print(read(borrowRead(sums), 1)) // 3
}
```

`startScan` 在独立原生线程上计算带溢出检查的 `i32` 前缀和。`resultBuffer` 等待并取回结果，所有别名合计只能取一次。即使不显式 `join`，离开 `parallel all` 也会等所有子任务退出。`requestStop` 是协作请求，不是强制终止。见[同时发起两次扫描](examples/workers.jx)。

### 隔离的 JX 标量函数与快速失败

```typescript
import { buffer, borrowRead, read, close } from "std.resource"
import { slot, submit, startMap, resultBuffer } from "std.task"

fn adjust(x: i32): i32 => x * 3 + 1
const q = slot()
submit(q, buffer(2))
parallel {
    const job = startMap(q, adjust)
    const owner = resultBuffer(job)
    defer close(owner)
    print(read(borrowRead(owner), 0)) // 1
}
```

`startMap` 在后台逐项执行经过验证的 JX 标量函数。`parallel` 在首个子任务失败时立即请求同组其他任务停止，`parallel all` 则让其他任务继续，两者离组前都要等待。标量函数不能捕获外部变量、调用未验证的函数或自行等待其他任务。见[两路变换示例](examples/parallel.jx)和[手册](docs/manual.md)。

`startMap` 还支持局部 `const`、条件返回和经过验证的纯函数组合。例如，下面的函数可直接用作 `startMap(q, calibrate)` 的第二个实参：

```typescript
fn calibrate(x: i32): i32 {
    if x < 0 { return 0 }
    const value = adjust(x)
    if value > 100 { return 100 }
    return value
}
fn adjust(x: i32): i32 => x * 2 + 3
print(calibrate(7)) // 17
```

每个变换连同助手展开后最多 64 个节点、最多 8 层调用。完整后台程序见[标定示例](examples/kernels.jx)。

**任务依赖与死锁检测**：在 `parallel` 或 `parallel all` 内用 `planScan`、`planMap` 创建待运行的任务，再用 `after`、`afterBoth` 或 `afterEither` 声明执行顺序。`runPlan()` 让满足条件的任务开始计算。运行时会拒绝没有出口的依赖环，报告任务编号和各条依赖的源码位置。例如 A 等 B 或 C、B 等 A 时，C 可以独立完成，因此允许执行；若再让 C 等 B，就会报错。见[四任务示例](examples/waits.jx)和[手册](docs/manual.md)。

**计划任务调度（v0.1.7）**：计划任务按组复用线程。短任务最多需要两条基础线程；多个大任务就绪时可按可用并行度扩至八条。等待依赖不占用执行线程。`startScan` 和 `startMap` 仍使用独立线程。

**跨任务只读扫描（v0.1.7）**：`planReadScan(b)` 直接借用缓冲区，不转移或复制输入，前缀和写入独立结果。多个读者可以共享输入，最后一个读者归还前禁止写入或转交。见[只读扫描示例](examples/read_scan.jx)。

**分片写回（v0.1.7）**：`planWriteMap(b, lo, hi, f)` 独占 `[lo, hi)`，允许多个任务并行变换同一缓冲区的不同区域。最后一个区间任务确认结束后写回成功分片。见[左右分片示例](examples/write_map.jx)。

**区间读写共存（v0.1.7）**：`planRangeScan(b, lo, hi)` 只扫描指定区间，结果下标从零开始。读区间可以重叠，与写区间必须错开。见[混合读写示例](examples/mixed_ranges.jx)。

**错误时先停止，再清理**：父代码或清理报错后，正在退出的组先停止接收工作并向未完成任务发出停止请求。`errdefer` 中等待任务不会误启动被拒绝的计划。清理仍按逆序执行，离组仍要等线程真正退出。见[两阶段交接示例](examples/audit.jx)和[并发安全验收记录](docs/concurrency-audit.md)。

### 限时等待与任务组截止时间

```typescript
import { buffer, close } from "std.resource"
import { slot, submit, startScan, setDeadline, joinFor, join, resultBuffer } from "std.task"

const q = slot()
submit(q, buffer(1024))
parallel {
    setDeadline(30000)
    const w = startScan(q)
    if joinFor(w, 10) == "timeout" {
        join(w) // 只是这次等待超时，任务没有被取消
    }
    print(close(resultBuffer(w))) // true
}
```

`joinFor` 限制一次等待，`setDeadline` 限制整个任务组，单位均为毫秒。嵌套组继承较早的截止时间。`cancelGroup()` 请求停止当前组；到期或整组取消后仍须等待工作线程退出，不能提前回收数据。见[可运行示例](examples/deadline.jx)和[手册](docs/manual.md)。

### 内置标准模块

[`std.math` 示例](examples/math.jx)用平方根和范围限制计算摇杆力度。运行 `jx examples/math.jx` 可看到 `62.5` 按半值取偶规则舍入为 `62`。

运行 [`jx examples/elementary.jx`](examples/elementary.jx) 可计算方向角，并用 `log1p` 和 `expm1` 保留微小变化。详见[三角、指数与对数](docs/elementary.md)。

开发版 VM 和 Linux x86-64 默认 `jx build` 的 [`std.numeric`](docs/numeric.md) 支持统计、矩阵、频谱和采样计算。运行 [`jx run examples/numeric.jx`](examples/numeric.jx) 查看示例。

Linux x86-64 可以用 `jx build examples/tui_snapshot.jx -o snapshot` 生成[独立仪表盘](examples/tui_snapshot.jx)。运行 `./snapshot` 可输出折线图、三维线框和平均负载进度条。

运行 [`jx run examples/tui.jx`](examples/tui.jx) 打开[终端仪表盘](docs/tui.md)。在 Linux x86-64 上也可用 `jx build examples/tui.jx -o dashboard` 编译，直接运行 `./dashboard`。[两种自举后端](docs/selfhost.md#终端绘图)也支持交互。

按 `b` 切换折线与柱状图，用方向键或鼠标拖动旋转三维线框，按 `q` 退出。重定向时只输出一帧纯文本。

开发版 VM 可以[离线读取模拟寄存器](examples/registers.jx)。运行 `jx run examples/registers.jx` 查看 Modbus/TCP 读数和 JSON 日志，无需接线或联网。

[`examples/industrial.jx`](examples/industrial.jx) 还会生成 SQLite 快照、压缩并核对摘要。这三步需要[系统 Python 及相关模块](docs/industrial.md)。

```typescript
import { min, max, isEven, isOdd } from "std.math"
import { isAscii, toUpper, toLower, codeAt, fromCode } from "std.ascii"

print(min(3, 8), max(3, 8), isEven(0), isOdd(-3)) // 3 8 true true
const name = "Jx-42"
if isAscii(name) { print(toUpper(name), toLower(name)) } // JX-42 jx-42
print(codeAt("JX", 0), fromCode(88)) // 74 X
```

[标准库示例](examples/stdlib.jx)可直接运行或严格编译，不需要安装包。`std.math` 与 `./std.math.jx` 分别指向内置模块和本地文件。VM 的 `min` 和 `max` 还支持浮点数。ASCII 转换和取码严格检查输入，普通字符串仍支持 Unicode。详见[操作手册](docs/manual.md)。

[文本与字节示例](examples/text_bytes.jx)用 `std.string` 查找、分割和替换文本，用 `std.bytes` 校验 UTF-8 并转换 32 位整数的字节序。

开发版 VM 和 Linux x86-64 默认 `jx build` 支持 [`std.regex`](docs/regex.md)。运行 [`jx run examples/regex.jx`](examples/regex.jx) 可从中文和表情混排的文本中提取车票编号，再用捕获组改写编号。

运行 `jx run examples/file_lines.jx -- input.jx report.txt` 可[统计行数](docs/file-tools.md)。示例最多读取 26 字节，已有报告不会被覆盖。

开发版可运行 `jx run compiler/main.jx -- examples/scalar.jx`，用 [JX 编写的前端](docs/frontend.md)解析文件、构建语法树并报告首错。

[自举编译器](docs/selfhost.md)已在 Linux x86-64 上连续三代生成相同的原生 ELF。使用现有 `jx` 和 Python 即可离线复验。

```sh
work=$(mktemp -d)
python3 -B tools/selfhost.py --seed "$(command -v jx)" --out "$work/boot" --native-only
cmp "$work/boot/native1" "$work/boot/native3"
"$work/boot/fmt" examples/scalar.jx
JX_LIST_DIR=examples "$work/boot/directory-count"
"$work/boot/report" 京都 大阪
# {"count":2,"names":["京都","大阪"],"note":null}
printf '%s\n' '{ "delay": null }' > "$work/input.json"
"$work/boot/read-json" "$work/input.json"
# {"delay":null}
"$work/boot/mean" '[1,2,3.75]'
# {"count":3,"mean":2.25}
```

以上步骤已用 v0.4.0 作为种子验证。自举的原生和字节码编译器都支持 [64 位整数](docs/selfhost.md#64-位整数)、[双精度浮点数](docs/selfhost.md#双精度浮点数)和[结构体与类型化 JSON](docs/selfhost.md#结构体与类型化-json)。

[均值示例](examples/json_mean.jx)接收非空 JSON 数组并输出样本数和均值。[类字面量示例](docs/selfhost.md#类的全字段字面量)演示如何跳过构造器的默认值计算。

两种自举后端都支持 [`std.math` 的 32 个函数](docs/selfhost.md#数学函数)。可用[摇杆力度](examples/math.jx)和[角度与对数](examples/elementary.jx)验证舍入和浮点运算。

[文本与字节示例](examples/text_bytes.jx)也能用两种自举后端运行，涵盖 Unicode 查找、[UTF-8 校验与大小端读写](docs/selfhost.md#字节序和-utf-8-校验)。

两个自举后端还支持 [正则与数值计算](docs/selfhost.md#正则与数值计算)。可运行 [regex.jx](examples/regex.jx) 提取车票编号，或用 [numeric.jx](examples/numeric.jx) 验证矩阵求解和频谱往返。

[时间与随机数](docs/selfhost.md#时间与随机数)和[深比较](docs/selfhost.md#深比较)也已覆盖两个后端。可运行 [time_random.jx](examples/time_random.jx) 和 [deep-equal.jx](examples/deep-equal.jx) 核对行为。

两种自举后端都支持[单继承与方法重写](docs/selfhost.md#单继承与方法重写)、[接口与动态分派](docs/selfhost.md#接口与动态分派)和[运行时引用环检查](docs/selfhost.md#运行时引用环检查)。

[函数值与闭包](docs/selfhost.md#函数值与闭包)支持多个回调共享状态，见[账户示例](examples/closures.jx)。[泛型类](docs/selfhost.md#泛型类)支持五种标量类型，见[泛型栈](examples/generic_stack.jx)。

[标准集合](docs/selfhost.md#标准集合)示例用队列和哈希表统计词频。[双变量错误处理](docs/selfhost.md#双变量错误处理)示例演示如何检查读取结果并取出首行。

[目录计数示例](examples/directory_count.jx)读取环境变量并统计直接子项。两种自举后端都支持[路径拼接、目录操作及子进程](docs/selfhost.md#linux-路径目录与进程)。

[自动组合](docs/selfhost.md#自动组合)支持创建私有组件、转发方法和处理同名冲突。[车队示例](examples/bench/fleet.jx)用两个独立里程表分别记录总里程和上次检查后的里程。

`jx` 和 [`jxc`](docs/selfhost.md#异常处理) 都支持用 `try/catch` 捕获运行错误，用 `throw` 抛出字符串。运行 `jx run examples/exceptions.jx` 查看[异常处理与清理顺序](docs/manual.md#异常处理)。

[块级清理](docs/selfhost.md#块级清理)支持 `defer` 和 `errdefer`。[槽位池示例](examples/cleanup.jx)演示正常返回和提前返回时如何归还槽位。

[计量示例](examples/bench/meters.jx)演示通过接口数组调用三种计量器。[电价计算示例](examples/bench/tariffs.jx)用三种计费规则处理 65,536 条用电记录。

[迭代示例](examples/iteration.jx)演示[解构](docs/selfhost.md#嵌套解构和具名实参)，[计数器](examples/methods.jx)演示[动态方法的具名实参](docs/selfhost.md#动态方法的具名实参)。

三代编译器生成相同的独立格式化程序 `fmt`、[JSON 编码示例](examples/json_encode.jx) `report` 和[文件解析示例](examples/json_read.jx) `read-json`。

写回验证需要 `/proc/self/fd`。自举编译器仍只支持 JX 子集，默认 `jx build` 继续使用生产后端。

运行 `jx run compiler/fmt.jx -- examples/scalar.jx` 可预览 [JX 格式化工具](docs/jx-formatter.md)的输出。支持检查、另存和核对原文后写回。

运行 `jx run examples/lexer.jx` 可查看[用 JX 编写的词法分析器](docs/lexer-bootstrap.md)如何扫描两行中文源码，列出 8 个词法单元的位置，并定位另一个输入中的错误。

[源码统计工具](docs/file-tools.md#03-e1-源码统计工具)统计行数和四类词法单元。首版限 26 字节，只接受词法子集，报告必须使用新文件名。

```sh
jx run examples/source_stats.jx -- input.jx report.txt
```

### v0.1.5：简洁语法、面向对象与调用点推断

在 v0.1.4 的基础上，顶层 `fn` / `function` 可用 `=>` 返回单个表达式；`if`、`while` 接花括号块时可省略条件外的括号，独立成行的 `import` 可省略分号。见[可运行示例](examples/modules/concise.jx)和[分阶段设计与验收](docs/concise-syntax.md)。

```typescript
fn adult(age: i32): bool => age >= 18
if adult(20) { print("成年") }
```

用 `class` 同时声明字段和构造入口，不用写 `new`。普通函数、构造调用和实例方法都可以先写位置参数，再写命名参数；这里跳过了 `age`，所以使用默认值 `18`。

```typescript
class User(name, age = 18, active = true)
const user = User("张三", active: false)
print(user.name, user.age, user.active) // 张三 18 false
```

上例由 VM 执行。严格 AOT 要求给每个字段标注类型，见[模块示例](examples/modules/users.jx)及其[类型声明](examples/modules/user.jx)。现有 `struct` 保持可用。

类体内直接写方法，不加 `fn`。字段名和参数重名时用 `this.` 区分，返回 `this` 可以继续操作同一实例。见[完整计数器示例](examples/methods.jx)。

```typescript
class Counter(value: i32 = 0) {
    set(value: i32) { this.value = value; return this }
    double() { value += value; return this }
    get() => value
}
print(Counter().set(21).double().get()) // 42
```

类可以重载二元 `+ - * / %`。只查左操作数的类，优先级不变，`==`、`!=` 仍做严格比较。见[向量示例](examples/operators.jx)。

`< <= > >=` 调用左侧类实例的 `compareTo(rhs)`，按返回的 `i32` 符号判断。`equals` 需显式调用，`==` 仍比较身份。见[排序示例](examples/ordering.jx)。

比较嵌套内容时，用 `import { deepEqual } from "std.compare"` 导入 `deepEqual(a, b)`。数组按顺序比较，结构体和类要求实际类型相同。两个位置可以共享同一对象，也可以各自持有内容相同的副本。每次调用最多检查 65,536 对值。见[深比较示例](examples/deep-equal.jx)。

```jx
class Vec(x: i32, y: i32) {
    operator +(rhs: Vec): Vec => Vec(x + rhs.x, y + rhs.y)
    operator *(k: i32): Vec => Vec(x * k, y * k)
}
const v = Vec(1, 2) + Vec(3, 4) * 2
print(v.x, v.y) // 7 10
```

单继承用 `:`，子类默认继承父类构造参数。方法重写可省略 `override`，写出时编译器会检查是否有对应的父类方法。见[多级继承示例](examples/inheritance.jx)。

```typescript
class Animal(name: string) {
    speak() => "动物叫声"
    describe() => `${name}：${speak()}`
}
class Dog : Animal {
    override speak() => "汪汪"
    original() => super.speak()
}
const dog = Dog("旺财")
print(dog.describe(), dog.original()) // 旺财：汪汪 动物叫声
```

用 `interface` 声明一组方法。实现类不用重复写签名里的类型。VM 和严格 AOT 都支持在同一个数组中存放不同实现，调用时按实际对象选择方法。见[多接口示例](examples/interfaces.jx)。

```typescript
interface Speaker { speak(): string }
class Dog : Speaker { speak() => "汪汪" }
class Cat : Speaker { speak() => "喵喵" }

const group: Speaker[] = [Dog(), Cat()]
for member in group { print(member.speak()) }
```

用普通字段 `engine: Engine` 公开组件，或用 `...Engine` 自动创建独立实例并转发方法。多个组件有同名方法时，外层类必须显式选择。见[双发动机示例](examples/composition.jx)。

```typescript
class Engine(power: i32) { start() => `启动 ${power} kW` }
class Car(power: i32, ...Engine(power))
print(Car(200).start()) // 启动 200 kW
```

`for in` 遍历数组、字符串或整数区间；先写元素，需要索引时再加一个名字。[嵌套解构](examples/nested_patterns.jx)也可以直接用在循环和函数参数中。见[遍历示例](examples/iteration.jx)。

```typescript
for n, i in 10..13 { print(i, n) } // 0 10，1 11，2 12
for [x, y] in [[1, 2], [3, 4]] { print(x + y) }
fn sum([a, b]: [i32; 2]): i32 => a + b
print(sum([2, 3])) // 5
```

严格 AOT 可按调用点推断函数的参数和返回类型。下面两种 `add` 调用分别编译成整数加法和字符串拼接，调用顺序不影响类型。见[可直接编译的示例](examples/inference.jx)。

```typescript
fn add(a, b) => a + b
print(add(2, 3), add("J", "X"), add(4, 5)) // 5 JX 9
```

### v0.1.4 新特性与迁移

**不兼容变更**：JX 不再加载 `.js`，源文件及模块统一用 `.jx`。迁移时还需检查导入路径、整数溢出、布尔条件和字符串拼接。详见[操作手册](docs/manual.md)。

用默认参数、字段简写和解构声明即可完成对象构造与取值：

```typescript
struct Point { x: i32, y: i32 }
fn point(x: i32 = 0, y: i32 = x): Point { return Point { x, y }; }
const { x, y: height } = point(7);
print(`坐标：${x}, ${height}`); // 坐标：7, 7
```

**v0.1.11 迁移**：不再接受 `===` 和 `!==`。用 `jx fmt main.jx --migrate` 预览，确认后追加 `--write`，改为 `==` 和 `!=`。

[完整示例](examples/modules/unpack.jx)演示了导入别名 `import { pair as makePair } from "./pairs";` 和数组交换 `[a, b] = [b, a];`。还支持语句级 `i++`、`i--`。`==`、`!=` 只做严格比较，不会把字符串转成数字。条件必须为布尔值；字符串与其他类型拼接请用模板或 `String(value)`。

### MVP 的边界

- **语法**：UTF-8 源码、中文标识符、`let` / `const`、赋值、算术及其复合赋值、比较、`==` / `!=`、三元表达式、`print` 和 `console.log`。
- **位运算**：`i32` 支持 `&`、`|`、`^`、`~`、`<<`、`>>`、`>>>` 及相应复合赋值。移位次数限 0 到 31。可写 `0b1010`、`0o755`、`0xFF_FF` 和 `1_000_000`。见[标志位示例](examples/flags.jx)。
- **控制流**：顶层声明函数，支持多语句函数体、局部变量、块级作用域、`if` / `else`、`switch` / `case`、`while`、`do…while`、`for`、`break`、`continue` 和提前返回。返回表达式须与 `return` 同行。未标注返回类型的函数可用 `return;` 或自然结束，结果为 `null`。标注返回类型时必须保证所有路径返回值，`while` 和 `for` 按可能执行零次处理，`do…while` 至少执行一次。
- **数组与字符串**：支持定长数组 `[T; N]` 与动态数组 `T[]`（`.push(x)`、`.pop()`）、索引读写、复合赋值、`arr.length`。VM / AOT 使用共享引用语义，`const` 限制绑定重赋值而非元素修改；复合索引赋值的目标和下标只求值一次，越界报 `index out of bounds`。VM 拒绝产生循环引用的写入，共享数组持久保存元素类型与定长/动态约束（类型边界先完整验证再提交），接受有限整数浮点索引（含 `-0`），`.length` 与 `indexOf` 返回 `i32`。字符串支持 Unicode 标量值 `.length`、`s[i]`、`s.slice(start, end)`、`s.indexOf(sub)` 及严格 AOT `Rc<str>` 拼接与内容比较。解析类型/后缀链受 64 层深度保护，深层无环数组迭代格式化和释放。
- **文件与 REPL**：使用自研栈式字节码 VM。不再加载 `.js`。`.jx`、REPL 和 `-e` 的十进制整数字面量限于 `i32`，整数运算检查溢出。支持 `i32` / `int32`、`f64` / `float64`、`bool`、`string` 的运行时边界检查。
- **调用**：VM 在没有待执行清理时复用返回类型相同的尾调用帧，普通调用深度上限为 1024。示例见 [相互尾递归](examples/tail.jx)。
- **默认构建**　`jx build` 与 `jx build --backend=jx` 使用同一个自研后端。Linux x86-64 产物直接调用内核接口。无法编译时直接报错，不会自动改用 Rust 或 VM。
- **C11 导出**　`jx build 文件.jx --backend=c -o 输出.c` 导出独立的 C 源码，支持数值、字符串和数组，可生成头文件供 C 调用。详见[导出 C11](docs/manual.md#导出-c11)。
- **禁止内存分配**　`jx build 文件.jx --no-alloc -o 输出` 在编译期拒绝可能分配托管内存的程序，适合裸机。详见[手册](docs/manual.md#禁止内存分配)。
- **动态库**　`jx build 文件.jx --emit=shared -o lib名称.so` 生成 Linux 动态库，加 `--target=x86_64-windows` 生成 `.dll`。函数可传入和返回数值、布尔、字符串与一维数组（含 `string[]`），可省略有默认值的参数，出错时可以把错误返回给调用方。需要 C 编译器。详见[生成动态库](docs/manual.md#生成动态库)。
- **Rust 参考后端**　`--backend=rust` 调用 `rustc` 链接静态 musl。只写 `--aot=strict` 也会选择 Rust。两者同时出现时，以显式后端为准。
- **目标选择** 运行 `jx build examples/scalar.jx --backend=jx --target=x86_64-linux -o scalar` 可显式选择 Linux x86-64。省略 `--target` 时目标相同。换用 `--target=aarch64-linux` 可从本机生成实验性 Linux AArch64 标量程序。见[使用示例](docs/manual.md#交叉生成-linux-aarch64-elf实验)。另可用 `--target=aarch64-none-virt` 构建[裸机样例](examples/virt.jx)，按[全系统模拟步骤](docs/manual.md#qemu-virt-裸机启动实验)从复位入口运行。
- **Windows x64 实验目标** 在 Linux x86-64 上运行 `jx build examples/answer.jx --backend=jx --target=x86_64-windows -o answer.exe` 可生成 [PE32+ 控制台程序](docs/manual.md#交叉生成-windows-x64-pe实验)。原有用例已通过 Wine 与原生 Windows Server 2025 测试。05-T1 新增用例目前只在 Wine 上运行过。
- **输出保护**　`-o` 必填，不覆盖已有文件。重复构建时请指定一个新路径。两种后端的产物运行时均不需要 `rustc`、JX 或源文件。
- **运行时依赖**见[宿主和生成程序的依赖清单](docs/native-backend-plan.md#linux-x86-64-依赖核对开发版)。可在 Linux x86-64 上用 `tools/runtime_probe.py` 核对内存、文件、时钟和线程调用。

运行 `cargo test --locked --offline` 可验证 CLI、异常输入、尾调用和 VM / 原生输出一致性。当前版本用于本机可信输入，没有不可信代码隔离能力。

完整测试中的[工业快照用例](docs/industrial.md)需要 `/usr/bin/python3` 3.11+、hashlib、zlib 和支持序列化的 sqlite3。

## 与 Node.js 和 C 比较示例性能

开发版另有[与 v0.2.0 的同机回归](docs/v0.3.0-regression.md)。它在三个负载上比较两版 JX、C、独立 Rust 和 Node.js，分别记录编译时间、运行时间、峰值内存和产物大小。

先按上文构建 musl release，再准备 Python 3.11+、Node.js 和支持 C11 与 Linux pthread 的 `cc`（可用 `CC=gcc` 指定编译器）。无需安装 Python 或 npm 包。

```sh
python3 tools/benchmark.py --runs 12 --json target/benchmark.json
python3 tools/benchmark_scalar.py --runs 5 --hot 32 --json target/scalar.json
```

通用基准的 AOT 列继续使用 Rust 参考后端，以便与历史记录比较。第二条命令单测[标量控制流](examples/bench/scalar_control.jx)，不计入下表或发布基准。`elf` 为自研 AOT，`rust` 为原严格 AOT，`jit` 和 `hot` 每轮核对机器码调用数。运行耗时含进程启动，构建时间与文件大小另列。

[C 对照程序](examples/c/)覆盖下表全部 41 项。源文件与 JX 同名，但三个奇偶判断共用 `parity.c`，两个多模块入口分别对应 `orders.c` 和 `dispatch.c`。六个后台用例用 pthread 创建真实线程，按原顺序核对结果；任务依赖由互斥锁和条件变量协调，限时等待使用 Linux 的 `pthread_timedjoin_np`。这些程序对照计算和数据流，不复刻 JX 的完整运行时安全检查。

| 任务 | JX | Node.js | 主要测量内容 |
| --- | --- | --- | --- |
| 问候与比较 | [hello.jx](examples/hello.jx) | 同一份源码 | 启动、解析和输出 |
| 带类型的函数 | [answer.jx](examples/answer.jx) | [answer.js](examples/node/answer.js) | 对照 VM、Node、AOT 编译、AOT 运行及编译加首次运行 |
| 递归 `fib(28)` | [fib.jx](examples/fib.jx) | 同一份源码 | 相同算法，1,028,457 次函数调用 |
| 百万步未标注循环 | [tail_loop.jx](examples/tail_loop.jx) | 同一份源码 | 相同 `while` 循环、相同输入；严格 AOT 可推断参数和返回类型，也可能优化常量输入 |
| 类型化循环 | [loop.jx](examples/loop.jx) | [tail_loop.jx](examples/tail_loop.jx) | 相同循环，JX 使用 `i32`；AOT 可能优化常量输入 |
| 百万步尾调用 | [tail.jx](examples/tail.jx) | [tail_loop.jx](examples/tail_loop.jx) | 相互尾调用与等价循环，实现不同，不能直接归因于引擎 |
| 32 位字分类 | [packets.jx](examples/bench/packets.jx) | 同一份源码 | 65,536 步伪随机位流、复合移位、`do…while`、`switch` 贯穿、旋转校验和 |
| 多语标签 | [labels.jx](examples/bench/labels.jx) | 同一份源码 | 8,192 次模板构造、索引、查找、切片、计数及数组解构 |
| 测站统计 | [telemetry.jx](examples/bench/telemetry.jx) | 同一份源码 | 20,000 条浮点读数、动态字段、缺失值、共享引用和对象解构，仅 VM 对照 Node |
| 二维滤波 | [stencil.jx](examples/bench/stencil.jx) | [stencil.js](examples/node/stencil.js) | 24×24 网格迭代 12 轮、3×3 整数卷积、嵌套数组、双缓冲交换、`push` / `pop` |
| 二叉树 | [tree.jx](examples/bench/tree.jx) | [tree.js](examples/node/tree.js) | 4,095 个节点，递归构造、别名修改叶子、两次加权遍历 |
| 订单结算 | [main.jx](examples/bench/orders/main.jx) | [main.mjs](examples/bench/orders/main.mjs) | 10,000 单、菱形模块依赖、实时绑定、默认参数、定价、折扣、配送和取消 |
| 任务分配模拟 | [schedule.jx](examples/bench/schedule.jx) | [schedule.js](examples/node/schedule.js) | 16,384 个任务分给 4 个模拟工作单元，比较 `class` 构造、命名参数与默认值；Node 使用选项对象，不代表实际并发性能 |
| 配送路线 | [routes.jx](examples/bench/routes.jx) | [routes.js](examples/node/routes.js) | 512 条路线，每条 8 站，按 Unicode 标量遍历分区、循环与参数解构、相邻站点加权距离及校验和 |
| 调用点推断 | [inference.jx](examples/bench/inference.jx) | 同一份源码 | 8,192 轮递归求和、布尔分支、整数与字符串交错传给同一个未标注函数 |
| 库存流水 | [inventory.jx](examples/bench/inventory.jx) | [inventory.js](examples/node/inventory.js) | 8 个货位共 16,384 次补货、出库与计价，涉及实例方法、字段遮蔽、链式调用；JX 使用命名参数，Node 使用选项对象 |
| 阶梯电价 | [tariffs.jx](examples/bench/tariffs.jx) | [tariffs.js](examples/node/tariffs.js) | 65,536 条记录各计三套账单，覆盖三级继承、方法重写、`super`、自动继承构造参数与显式转发 |
| 多态计量器 | [meters.jx](examples/bench/meters.jx) | [meters.js](examples/node/meters.js) | 65,536 轮按索引选择三种有状态的计量器，比较直接调用、接口数组和通过接口参数运行时分派的综合耗时 |
| 装配线模拟 | [assembly.jx](examples/bench/assembly.jx) | [assembly.js](examples/node/assembly.js) | 4 条独立装配线共运行 16,384 个节拍，两个料箱分别补货和扣减，显式处理同名方法，自动转发产量记录 |
| 配送车队 | [fleet.jx](examples/bench/fleet.jx) | [fleet.js](examples/node/fleet.js) | 6 辆车共 20,480 趟，按接口选择车辆，逐趟创建运单，经两级 `super` 计价，跟踪里程、货量、保养和校验和 |
| ASCII 测站报头 | [ascii.jx](examples/bench/ascii.jx) | [ascii.js](examples/node/ascii.js) | 8,192 条记录，剔除非 ASCII 报头，规范大小写并按通道奇偶汇总读数跨度 |
| 按槽转账 | [loans.jx](examples/bench/loans.jx) | [loans.js](examples/node/loans.js) | 32,768 笔，同一数组的两个别名，检查槽位重叠、余额总和和逐笔校验值 |
| 加权采样 | [readings.jx](examples/bench/readings.jx) | [readings.js](examples/node/readings.js) | 16,384 笔，借用计数、累计值字段和权重数组元素，核对两台仪表及逐笔校验值 |
| 跨模块发货 | [main.jx](examples/bench/dispatch/main.jx) | [main.mjs](examples/bench/dispatch/main.mjs) | 16,384 笔，从另一模块导入借用助手，按库存上限发货，核对两处码头、四个货位和逐笔校验值 |
| 双区轮换 | [ranges.jx](examples/bench/ranges.jx) | [ranges.js](examples/node/ranges.js) | 8,192 轮，轮换同一数组的两个半区，按相邻元素更新，核对首尾值和逐轮校验值 |
| 槽位归还 | [cleanup.jx](examples/bench/cleanup.jx) | [cleanup.js](examples/node/cleanup.js) | 16,384 批，普通返回和提前返回时分别归还两个或一个槽位，核对池内顺序与逐批校验值 |
| 缓冲区交接 | [resources.jx](examples/bench/resources.jx) | [resources.js](examples/node/resources.js) | 8,192 批，独占写入后交给两份读租约，核对关闭中读取的校验值和最终关闭数量 |
| 所有权接力 | [ownership.jx](examples/bench/ownership.jx) | [ownership.js](examples/node/ownership.js) | 16,384 次，写租约存续时尝试交接，归还后转移，核对旧句柄失效次数、四个槽的累计值和逐步校验值 |
| 单槽投递 | [handoff.jx](examples/bench/handoff.jx) | [handoff.js](examples/node/handoff.js) | 8,192 批，首份接收或取消后重试第二份，核对满槽拒绝、接收和取消次数及接收序列校验值 |
| 后台前缀和 | [workers.jx](examples/bench/workers.jx) | [workers.js](examples/node/workers.js) | 4 个原生工作线程各扫描 8,192 项，按启动顺序校验每个前缀。Node 使用 `worker_threads` 和缓冲区转移，双方都计入线程启动与退出 |
| 并行标量变换 | [parallel.jx](examples/bench/parallel.jx) | [parallel.js](examples/node/parallel.js) | 四路各处理 8,192 项，分别限幅、平方、线性校正和取绝对值，核对总和及位置校验值。单逻辑核采样，不衡量多核加速 |
| 限时等待 | [deadline.jx](examples/bench/deadline.jx) | [deadline.js](examples/node/deadline.js) | 共享截止时间，两路各 8,192 项，等待前缀和与标量变换，核对所有结果而非调度时序 |
| 双路标定 | [kernels.jx](examples/bench/kernels.jx) | [kernels.js](examples/node/kernels.js) | 两路各 8,192 项，过滤缺测值、校正偏移并限幅，核对零值数、限幅数、总和与位置校验值 |
| 四路依赖 | [waits.jx](examples/bench/waits.jx) | [waits.js](examples/node/waits.js) | 四路各 4,096 项，先声明选择等待及双前驱，再按指定顺序读取平方差，核对总和与位置校验值 |
| 两阶段交接 | [audit.jx](examples/bench/audit.jx) | [audit.js](examples/node/audit.js) | 四路各 4,096 项，按依赖变换后将结果缓冲区再次交给前缀和任务，核对各路末项总和及全部位置校验值 |
| 堆排序 | [heapsort.jx](examples/bench/heapsort.jx) | [heapsort.js](examples/node/heapsort.js) | 8,192 个含重复值的键，原地建堆、下沉与有序序列校验 |
| 广度优先搜索 | [bfs.jx](examples/bench/bfs.jx) | [bfs.js](examples/node/bfs.js) | 遍历 16,384 个顶点、每点 3 条有向边，校验从起点到各点的距离 |
| 0/1 背包 | [knapsack.jx](examples/bench/knapsack.jx) | [knapsack.js](examples/node/knapsack.js) | 128 件物品、容量 1,024，逆序更新一维动态规划表 |
| 整数矩阵乘法 | [matmul.jx](examples/bench/matmul.jx) | [matmul.js](examples/node/matmul.js) | 48×48 行主序，按 i-j-k 顺序计算，校验迹、总和及每项点积摘要 |
| 二分下界 | [bisect.jx](examples/bench/bisect.jx) | [bisect.js](examples/node/bisect.js) | 8,192 项有序表，16,384 次乱序查询，包含重复值、缺失和两端越界 |
| 位图素数筛 | [sieve.jx](examples/bench/sieve.jx) | [sieve.js](examples/node/sieve.js) | 用 2,048 个 32 位字标记合数，核对 65,536 以内的素数序列 |

另有独立的[区间并行专项](docs/concurrency-audit.md)：`python3 tools/benchmark_partitions.py --runs 18 --json target/partitions.json`。继承当前 CPU 亲和性，对比严格 AOT 和 C 的原地、暂存写回模式；两种 C 模式都测逐批分配和跨批复用，不纳入发布基准。

从 v0.1.7 起，VM 和严格 AOT 会在运行时检测 AVX2，加速前缀和、常量映射、平方、乘加、绝对值与限幅，保留中间结果的溢出检查。

区间专项可用 `--size` 设置每个区间的项数（2 到 262,144）。`--c-native` 只给 C 添加 `-march=native`，`--c-avx2` 使用手写 AVX2 C 内核，要求项数为 256 的倍数。两者不可混用。

```sh
# 复现 Actions 的并行专项；不改动原始示例文件
python3 -B tools/benchmark_matrix.py --runs 3 --json target/partitions.json
```

[专项矩阵](tools/benchmark_matrix.py)先绑定一个逻辑核，再使用进程可用的全部逻辑核。每档测试 31、4,097、65,536、262,144 项，分别覆盖短标量、跨分片尾部、扩容阈值及大数组。最大规模再单测本机指令集 C 和手写 AVX2 C。

每组先用安全检查 VM 核对输出，再对严格 AOT 和 8 种 C 配置逐轮编译、运行、校验。只有一个可用核或不支持 AVX2 时，摘要注明跳过原因。不能把不同 CPU、规模、指令集的样本合为一个加速比。

常规基准共 41 个用例，其中 39 个还测量严格 AOT。后 35 个综合用例的期望输出由[独立 Python 算法](tools/test_benchmark.py)核验，参考计算不计时。`benchmark.json` 的 `same_source` 和 `features` 分别说明 JX 与 Node.js 是否共用源码、主要涉及哪些语言特性，不代表精确的代码覆盖率。多语标签只对基本多文种平面内的文字操作索引，避免把 JX 的 Unicode 标量和 Node 的 UTF-16 码元混为一谈。交互按键、命令补全、更新和错误路径由专项测试验证，不纳入正常计算耗时。

严格 AOT 和 C（`-O2`、`-O3`）每轮都重新编译、链接，再运行新产物。合计取每轮「编译 + 首次运行」之和的中位数，而不是两个中位数相加。C 使用系统编译器的默认链接方式，JX 为静态 musl，启动开销可能不同。

JSON 记录 `cc`、`cc_path`、`c_flags` 和每项的 `c_file`。`samples_ms` 和 `median_ms` 中，`c_o2`、`c_o3` 是运行耗时，后缀 `_build` 表示编译，`_total` 表示合计。`aot_over_c` 是 AOT 与对应 C 运行时间的中位数之比，小于 1 表示 AOT 更快。不支持 AOT 的两项仍运行 C，比值留空，表中显示 `—`。

每个实现先跑一次校验，再轮换顺序、绑定同一逻辑核采样。每次新建进程，逐次检查退出状态和输出。报告给出包含启动和 I/O 的耗时中位数，不是常驻进程的稳态吞吐量。输出不符则中止基准，不上传报告，不影响 CI 或发布。

## CI 与自动发布

[CI 与发布](.github/workflows/ci.yml)负责格式检查、Clippy、测试、musl 构建及打包验证。分支、PR 和手动运行不发布，所有路径都不运行性能基准。

默认分支通过后保留 14 天候选包。新推送的 `vX.Y.Z` 标签须匹配 `Cargo.toml`，优先[复用同一提交已验收的发布包](docs/ci-reuse-plan.md)。无候选时完整验证；来源或摘要冲突则停止。

Release 页面提供 Linux x86-64 musl 程序、`.tar.gz` 和 `SHA256SUMS`。 [语法说明与操作手册](docs/manual.md)独立维护，压缩包内保留离线版 `MANUAL.md`，不再把手册或使用步骤放进发布正文。

[独立 Benchmark 工作流](.github/workflows/benchmark.yml)在发布成功后下载并核对该版本程序，使用同一提交的用例。单核常规基准每项 12 轮，区间专项每组 3 轮，结果分别附到该版的 `benchmark.json`、`partitions.json`。

报告记录程序 SHA256、CPU、工具链与原始样本。基准失败或超时不影响发布，可单独重试。不会改写发布正文、校验表或已有附件。

发布说明包含[本版变化](docs/releases/v0.4.0.md)。验收进度按标签提交的[公开验收清单](docs/roadmap.toml)和本次 [CLI 测试](tests/cli.rs)生成。每个键对应一个测试名，通过才计入进度。正文按阶段汇总通过数，不逐条展开已通过的用例。第一个未完成阶段的剩余项自动列为下一阶段计划。新目标只需加入清单，无需手改历史 Release。

## 后续设计方向

[v0.3.0 与后续开发路线图](docs/v0.3.0-plan.md)从用 JX 编写源码统计工具开始，分阶段推进标准库、宿主独立化、跨平台运行与编译器自举。

以下为完整目标，不是 MVP 已实现的功能清单。完整语言的热点 JIT、混合 AOT、挂起帧跨线程迁移与完整标准库仍待实现。

| 领域 | 目标 |
| --- | --- |
| 语言 | 可选静态类型、Unicode、泛型、闭包、空值检查、`try/catch`、双变量错误处理与 `defer` |
| 执行 | 自研 VM、GC、调度器与 JIT，支持尾调用、静态编译、混合 AOT 及按需裁剪 |
| 并发 | 标准异步与显式协程分开，借助轻量任务、独立执行域、原生线程和进程并行工作 |
| 系统 | POSIX 风格接口、直接 C ABI、位域、紧凑布局，以及受检查的底层内存操作 |
| 标准库 | [标准库与数学库路线图](docs/stdlib-plan.md)：从文件 I/O 与基础数学起步，逐步提供 JSON、Protobuf、网络、RPC 和可选科学计算 |

[JX 设计纲要](docs/design.md) · [语言设计取舍清单](docs/language-choices.md) · [标准库与数学库计划](docs/stdlib-plan.md)

## 平台与实现路线

当前用 Rust 和 musl 在 Linux x86-64 上构建 JX 宿主。语法前端先只支持本机，其他宿主的适配延后。[原生后端计划](docs/native-backend-plan.md)从可独立编译的标量函数起步，逐步扩大 JIT 和 AOT 共享后端的覆盖范围。

[v0.1.10 计划与验收](docs/v0.1.10-plan.md)列出原生后端、热点计数和内存边界。挂起帧迁移与非阻塞 I/O 仅在测试构建中验证，不是命令行功能。

[跨平台交叉编译与裸机运行计划](docs/target-platforms.md)以同一份 JX 源码为起点，为不同 CPU、操作系统和板卡分别生成原生产物。当前优先完成 Linux 版，先在 Linux x86-64 验收。裸机支持暂停，保留已有 QEMU virt 实验目标和验证记录。

## 吉祥物

JX 的吉祥物是系着薄荷绿围巾的「小四不像」。标准表情、眨眼表情及其 SVG、PNG 素材统一取自 [assets/icons/](assets/icons/)。它的鹿角像一对留有开口的花括号。「三面合围」指类型、内存与资源生命周期的约束；「一侧留白」指开发者仍可选择动态脚本、静态编译或显式的原生接口。

## 许可证

JX 采用 [MIT 许可证](LICENSE)。
