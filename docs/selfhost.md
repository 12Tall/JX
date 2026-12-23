# 用 JX 编译下一代编译器

实验编译器 `jxc` 可以用自己的源码构建下一代 Linux x86-64 原生编译器。它也能生成 JXB1 字节码。两条路径都已连续三代逐字节复验。

原生编译器能重建解析工具和[格式化工具](jx-formatter.md)。三代原生编译器生成的格式化程序逐字节相同，可独立预览、检查、另存和写回源码。

默认 `jx build` 仍使用生产后端。下面的 `--native` 仅供实验编译器使用。

## 只复验原生编译器

在 Linux x86-64 仓库根目录操作。使用 `jx` v0.4.0 或兼容的开发版、Python 3.11+ 和可用的 `/proc/self/fd`。后者用于验证格式化工具的写回操作。子进程测试使用 `/bin/true`、`/bin/false`、`/bin/echo` 和 `/usr/bin/printenv`。

```sh
seed=$(command -v jx)
work=$(mktemp -d)
python3 -B tools/selfhost.py --native-only --seed "$seed" --out "$work/native"
cmp "$work/native/native1" "$work/native/native2"
cmp "$work/native/native2" "$work/native/native3"
"$work/native/fmt" examples/scalar.jx
mkdir "$work/sample-dir"
touch "$work/sample-dir/甲" "$work/sample-dir/.hidden"
JX_LIST_DIR="$work/sample-dir" "$work/native/directory-count"
# 2
"$work/native/report" 京都 '东"京'
# {"count":2,"names":["京都","东\"京"],"note":null}
printf '%s\n' '{ "station": "京都", "delay": null }' > "$work/input.json"
"$work/native/read-json" "$work/input.json"
# {"station":"京都","delay":null}
"$work/native/mean" '[1,2,3.75]'
# {"count":3,"mean":2.25}
printf 'let n=1+2;\n' > "$work/sample.jx"
"$work/native/fmt" "$work/sample.jx" --write
"$work/native/fmt" "$work/sample.jx" --check
env -i "$work/native/native3" compiler/compile.jx "$work/check.jxe" --native
cmp "$work/check.jxe" "$work/native/native1.jxe"
readelf -lWd "$work/native/native3"
```

第 1 代由种子 VM 执行 `compiler/compile.jx` 生成。随后每一代都用自己的 ELF 编译同一份源码。编译进程使用空环境，运行时无需 Rust、JXB1 解释器或动态链接器。

每代输出的 JXE1 文件包含完整 ELF 的十六进制编码。脚本检查布局、解码并设置执行位。第 2、3 代在执行前还须和首代逐字节相同。脚本只处理可信构建，布局检查不构成沙箱。

## 同时复验原生、字节码及诊断

在 Linux x86-64 仓库根目录操作。需要 Rust、已安装的 `x86_64-unknown-linux-musl` 目标、Python 3.11+ 和可用的 `/proc/self/exe`。自举过程不下载依赖。

```sh
cargo build --locked --offline --release --target x86_64-unknown-linux-musl
seed=target/x86_64-unknown-linux-musl/release/jx
work=$(mktemp -d)
python3 -B tools/selfhost.py --seed "$seed" --out "$work/boot"
env -i "$work/boot/stage2" examples/answer.jx "$work/answer.jxb"
"$work/boot/jxb" link "$work/answer.jxb" "$work/answer"
env -i "$work/answer"
```

完整复验还用默认 `jx build` 编译 16 个借用程序，逐一核对生产 ELF 的输出。`--native-only` 保留对旧种子的兼容，跳过这一步。

最后一行应输出 `JX 42`。复验脚本只创建新目录。`jxc` 和链接器只创建新文件，重复运行请换用新路径。封装字节码的程序需要 Linux 和可用的 `/proc/self/exe`。

## 生成独立的原生程序

接着用原生编译器构建同一份源码。最后两行可检查文件大小、可执行段和动态依赖。

```sh
env -i "$work/boot/native2" examples/answer.jx "$work/answer.jxe" --native
"$work/boot/jxb" link "$work/answer.jxe" "$work/answer-native"
env -i "$work/answer-native"
wc -c "$work/answer-native"
readelf -lWd "$work/answer-native"
```

本机得到 1,378 字节的 ELF，输出 `JX 42`。它只有一个只读可执行的加载段和不可执行栈声明。程序通过 Linux 系统调用输出和退出，运行时无需字节码解释器、动态链接器或 `/proc`。

| 步骤 | 由谁完成 |
| --- | --- |
| 解析、名称绑定与控制流 | 两种输出共用同一个 JX 前端，先在内存中生成指令 |
| 生成机器码 | [x64.jx](../compiler/x64.jx) 分配栈帧和全局槽，生成运算、分支、调用和检查 |
| 清理与异常 | [cleanup64.jx](../compiler/cleanup64.jx) 逆序执行清理动作，恢复捕获异常的调用帧并传入首错 |
| 输出与错误处理 | [print64.jx](../compiler/print64.jx) 生成整数格式化、短写重试和错误退出代码 |
| 64 位整数 | [int64.jx](../compiler/int64.jx) 生成有符号整数运算、移位和转换，检查范围与溢出 |
| 浮点数 | [float64.jx](../compiler/float64.jx) 生成 SSE2 加减乘除、比较与转换指令，用 x87 的 `FPREM` 循环计算余数 |
| 数学函数 | [math_native.rs](../compiler/host/math_native.rs) 读取带类型标签的实参，调用[公共实现](../compiler/host/math.rs)，返回结果或错误 |
| 正则与数值计算 | [字节码适配器](../compiler/host/library.rs)与[原生适配器](../compiler/host/library_native.rs)将运行时值转换为共享算法的输入和结果 |
| 字节序与 UTF-8 校验 | 内置生产版 [bytes.jx](../src/stdlib/bytes.jx)，[int64.jx](../compiler/int64.jx) 生成无符号范围检查 |
| 数组操作 | [array64.jx](../compiler/array64.jx) 生成数组分配、索引检查、扩容和嵌套打印代码 |
| 字符串操作 | [text64.jx](../compiler/text64.jx) 生成按字符访问、按内容判等、查找、拼接、拆分、替换和转换代码 |
| 对象与类 | [objects64.jx](../compiler/objects64.jx) 按插入顺序保存动态字段，按声明布局访问类与结构体字段，检查键是否存在 |
| JSON 解析 | [reader.rs](../compiler/host/reader.rs) 将已校验的值写入原生内存，复用[语法解析器](../src/value/json_syntax.rs)和[临时树](../src/machine/x64/reader_common.rs) |
| 字符分类 | [unicode64.jx](../compiler/unicode64.jx) 按标量解码 UTF-8，二分查找字符属性，生成转义文本 |
| 文件与参数 | [files64.jx](../compiler/files64.jx) 处理参数、退出码和配对结果。文件服务复用生产后端的 Linux 系统调用 |
| 生成文件 | [elf.jx](../compiler/elf.jx) 写 ELF 头、常量池，回填相对地址，用十六进制文本 JXE1 传递完整镜像 |
| 发布 | `jxb link` 检查编码及基本 ELF 布局，解码并原子创建可执行文件。验收脚本确认最终文件与 JX 生成的字节完全相同 |

支持 `i32`、`i64`、`f64`、布尔值、`null`、UTF-8 字符串、定长与动态数组、结构体、动态对象、基础类、带默认参数的函数和模块全局变量。整数支持加减乘、取余、位运算和比较。内置除法返回浮点数。

支持普通递归。当前调用帧没有待执行的清理动作或异常处理器，且返回约束兼容时，尾调用复用调用帧。参数数量不同或函数与实例方法交替调用时，原生后端会移动实参并保留原调用者的返回地址。算术运算符方法（`+`、`-`、`*`、`/`、`%`）位于尾位置时同样复用调用帧，与种子 VM 一致；比较运算要在 `compareTo` 返回后转换结果，不复用。

与种子 VM 一样，自举字节码和原生程序都最多允许 1,024 层嵌套调用，超出时报告可捕获的 `call depth exceeded`；尾调用不计层数。`catch` 捕获后恢复为捕获处所在帧的深度。清理动作重新计数，自身算第 1 层，其内还可嵌套 1,023 层。原生程序另保留 2 MiB 栈空间检查，单帧过大时报告 `native stack limit`。自举编译器编译自身时调用栈最深 112 层；在表达式、语句、类型和模式各 64 层的嵌套上限内，实测最深约 322 层。

动态类型错误、整数溢出、非法移位和整数对零取余可以用 [`try/catch`](#异常处理) 捕获。未捕获的异常会向标准错误写入诊断并退出。

原生路径直接读取中间指令数组，取消了 32,768 行指令和函数头的限制。不同指令生成的机器码长度不同，行数无法准确反映实际开销。

[ELF 生成器](../compiler/elf.jx)和同版 `jxb` 共用 16 MiB 的文件预算。JXE1 用两个十六进制字符表示一个字节，文件头和末尾换行共占 6 字节，因此最多能传递 8,388,605 字节的 ELF。

生成器保留整段机器码，单独预留待回填的 4 字节槽。跳转距离和标签位置仍按字节计算。链接时请使用同版 `jxb`，旧版可能拒绝大镜像。

原生编译器在按需扩展的内存池中保存语法树、指令、跳转信息和编码结果。复杂程序可能在达到文件上限前耗尽连续低地址空间。编译失败时不创建目标文件。

每个函数最多 64 个参数和 256 个局部槽，调用入口检查约 2 MiB 栈预算。类和结构体共享 5 到 65,535 的类型编号，其余编号留给内置值。

指定 `--native` 后，遇到未支持的指令会报错并停止发布。JXE1 含可执行机器码，布局检查无法验证程序行为，只能使用可信输入。

### 文件服务与 Unicode

| 模块 | 原生子集 |
| --- | --- |
| `std.process` | `argCount`、`arg`、`setExitCode` |
| `std.path` | `joinPath` |
| `std.fs` | `readText`、`writeTextNew`、`replaceTextIfUnchanged`、`makeDir`、`removeDir`、`readDir` |
| `std.os` | `currentDir`、`getEnv`、`processId`、`runProcess` |
| `std.io` | `readStdin`、`writeStdout`、`writeStderr` |
| `std.unicode` | `isAlphabetic`、`isAlphanumeric`、`isWhitespace`、`quoteChar`、`utf8Length`、`utf8ByteAt` |

前三个字符分类接口要求非空且每个标量都匹配。`quoteChar` 只接受一个标量。原生后端使用[内置字符表](../compiler/tables.jx)，当前为 Unicode 18.0.0，共 2,449 段。

JXB1 宿主使用构建它的 Rust 标准库。Rust 1.100.0 对应 Unicode 18.0.0，Rust 1.93.0 对应 Unicode 17.0.0。两种后端运行时都无需读取外部字符表。

[适配代码](../compiler/host/services64.S)复用 [read_text.S](../src/machine/x64/read_text.S) 的 UTF-8 校验、限长读取、短写重试和排他发布。原生程序直接调用 Linux。读写出错时，数据槽为 `null`，错误槽为错误类别。

[写回服务](../compiler/host/replace64.S)只在程序调用替换函数时加入镜像。它通过 `/proc/self/fd` 重新打开已固定的普通文件，并在同一目录内暂存新内容。

提交前逐块核对旧内容，检查路径、文件标识、权限和时间戳，再原子重命名。最后一次核对和重命名之间仍有竞争窗口，请避免并发写同一文件。详见[写回限制](file-tools.md#开发版核对原文后替换文件)。

[生成器](../tools/selfhost_tables.rs)离线生成 [tables.jx](../compiler/tables.jx) 的字符表、文件服务、后台扫描和映射、引用环检查、数学函数、浮点转换和 JSON 读写代码。浮点转换和 JSON 解析共用一个原生模块，使用其中任一功能时嵌入。

生成器还会把[标准集合模板](../src/stdlib/collections)、[缓冲区](../compiler/stdlib/resource.jx)和[同步任务槽](../compiler/stdlib/task.jx)嵌入表中。编译用户程序时无需这些源文件。

更新内置标准库源码、集合模板、工具链、共享语法、原生服务或汇编后，在仓库根目录重新生成并比较。此操作使用 Linux x86-64 的 Rust 和 rust-lld。使用已有表的自举过程无需调用它们。

```sh
rustc --edition 2024 -Dwarnings -O tools/selfhost_tables.rs -o "$work/tables"
"$work/tables" > "$work/tables.jx"
cmp compiler/tables.jx "$work/tables.jx"
```

### Linux 路径、目录与进程

[目录计数程序](../examples/directory_count.jx)读取运行时的 `JX_LIST_DIR`，缺失时回退到当前目录。只统计直接子项，包括隐藏项。上面的自举命令会生成可直接运行的 `directory-count`。

| 调用 | 约定 |
| --- | --- |
| `joinPath(base, part)` | 只拼接路径，保留 `..`。第二段必须是相对路径。拼接结果最多 4095 个 UTF-8 字节。 |
| `makeDir(path)`、`removeDir(path)` | 成功时返回原路径。只新建一层，只删除空目录。 |
| `readDir(path, limit)` | 名称间以 NUL 分隔，顺序不固定。上限按 UTF-8 字节计算，包含分隔符。 |
| `currentDir()`、`getEnv(name)` | 运行时读取。变量值为空时返回空字符串，缺失时返回 `NotFound`。 |
| `processId()` | 直接返回当前进程的 `i32` 编号。 |
| `runProcess(path, args)` | 路径中须含 `/`。参数按字符串数组逐项传递，最多 128 项，含终止符共 65,536 字节。 |

`runProcess` 同步等待子进程。子进程使用空环境，继承工作目录与标准流。程序正常退出时，非零退出码也属于成功结果。启动失败或被信号终止时，检查错误变量。

原生版复用 [Linux 平台服务](../src/machine/x64/platform.S)，字节码运行时复用[生产版标准库](../src/stdlib/fs.rs)。详见[错误类别和边界](file-tools.md#05-c1-目录环境与子进程)。

### 双变量错误处理

`std.fs`、`std.io` 和 `std.path` 表中所列的函数、`std.process.arg` 以及 `std.os` 中除 `processId` 外的函数，都用两个变量接收一次调用的结果。

```jx
import { readText as load } from "std.fs"

fn firstLine(path: string): string {
    const text, err = load(path, 4096)
    if err != null { return err }
    const end = text.indexOf("\n")
    return end < 0 ? text : text.slice(0, end)
}

print(firstLine("note.txt"))
```

上例读取最多 4096 字节的文件。读取成功时返回第一行，文件不存在时返回 `NotFound`。文件超过上限时读取失败。

| 场景 | 两种自举后端的检查规则 |
| --- | --- |
| 声明 | 直接调用函数，按位置传参。可用 `_` 丢弃任一绑定，不能直接导出这对绑定 |
| 读取数据 | 和 `jx check` 一样，编译时必须能证明同一次调用成功。丢弃错误、只打印错误或检查另一次调用都不够 |
| 判断 | 检查 `err == null` 或 `err != null`，可交换两侧或用 `!` 取反。支持成功分支、三元表达式的成功一侧和由成功条件进入的循环体 |
| 提前退出 | 失败分支执行 `return`、`break` 或 `continue` 后，继续执行的路径可读数据 |
| 闭包 | 不能直接捕获这两个绑定中的任一个。可在成功分支中写 `const saved = text`，让闭包捕获 `saved` |

`setExitCode` 只用于独立语句或延迟调用。清理行为见[块级清理](#块级清理)。

### 64 位整数

原生和字节码编译器都支持有符号 64 位整数。超出 `i32` 范围的十进制整数自动使用 `i64`。十六进制、八进制、二进制字面量仍按 32 位位模式解释。

```jx
fn add(a: i64, b: i64): i64 => a + b
print(add(2147483647, 1)) // 2147483648
const row = JSON.parse('{"count":9007199254740993}')
row.count += 2
print(JSON.stringify(row)) // {"count":9007199254740995}
print(i64(-1) >>> 1)       // 9223372036854775807
```

| 操作 | 规则 |
| --- | --- |
| 混合位宽 | 与 `i64` 运算时，先将 `i32` 有符号扩展到 64 位。显式声明的整数变量、形参、返回值和类字段按声明位宽检查 |
| 加、减、乘、取负 | 超出有符号范围时报错。两个 `i32` 相加仍按 32 位检查，可用 `i64(x) + y` 提前加宽 |
| 字面量上下文 | 与种子 VM 相同：初始化 `i64` 变量、传给 `i64` 形参（含具名实参和构造器）、形参默认值、返回值、结构体字段，以及 `i64` 数组字面量的元素中，整数字面量先按 `i64` 处理，所以 `const v: i64 = 2147483647 + 1` 得到 `2147483648`。对本函数中显式声明为 `i64` 的局部变量赋值时同样处理；全局变量、被闭包捕获的变量、可空类型、方法实参、`push` 和行或字段写入先按 `i32` 求值 |
| 取余 | 除数为零时报错。`-9223372036854775808 % -1` 等于零 |
| 位运算 | 支持按位与、或、异或、取反。64 位移位次数为 0 到 63，`>>` 补符号位，`>>>` 补零 |
| 转换 | `i32(x)` 和 `i64(x)` 检查范围。浮点输入必须有限且没有小数部分 |

写入 `i64[]` 或 `[i64; N]` 时，运行时会把 `i32` 元素提升为 `i64`。原生程序每次生成新的 `i64` 值占用 8 字节，内存在进程退出时释放。

### 双精度浮点数

原生和字节码路径都支持 `f64` 与 `float64`。带小数点或指数的十进制字面量为 `f64`。可以直接对 JSON 小数做计算，参见[求均值示例](../examples/json_mean.jx)。

```jx
fn half(x: f64): f64 => x / 2
const row = JSON.parse('{"value":3.5}')
row.value = half(row.value) + 2.5e-1
print(JSON.stringify(row)) // {"value":2.0}
print(1 / 2, -7.5 % 2)    // 0.5 -1.5
```

| 场景 | 行为 |
| --- | --- |
| 运算 | `i32` 可自动提升到 `f64`，两个 `i32` 相除也得到 `f64`。浮点余数按向零截断的商计算 |
| 转换 | `i64` 参与浮点运算或除法前须显式转换。`f64(x)` 可能舍入大整数，超过 2⁵³ 时尤其需要留意 |
| 特殊值 | `1/0` 得到 `Infinity`，`0/0` 得到 `NaN`。`NaN` 与自身不相等，所有大小比较都为假。JSON 编码拒绝非有限值 |
| 索引 | 数组下标、字符串下标及切片边界可使用整数值的有限浮点数。`-0.0` 表示下标零，非整数和越界会分别报错 |

原生程序启动时，每种写法的浮点常量只解析一次。每个新浮点运算结果占 8 字节，进程退出时释放。仅在显示或编码时转换成十进制文本。长循环仍可能耗尽内存。

### 数学函数

两种后端均支持 `std.math` 的 32 个函数。可按需导入或起别名，调用时使用位置参数。

```jx
import { sqrt, clamp as limit, round, isNegativeZero } from "std.math"
const distance = sqrt(3 * 3 + 4 * 4)
print(round(limit(distance / 8, 0, 1) * 100)) // 62
print(isNegativeZero(round(-0.5)))           // true
```

| 函数 | 行为 |
| --- | --- |
| `min`、`max`、`abs`、`clamp` | 保留整数宽度，混用整数时提升到 `i64`。整数绝对值溢出或上下界无效会抛错 |
| `isEven`、`isOdd` | 检查 `i32` 的奇偶性 |
| `isNaN`、`isFinite`、`isInfinite`、`isNormal`、`isSubnormal`、`isNegativeZero` | 判断特殊值、正规数、次正规数和负零 |
| `floor`、`ceil`、`trunc`、`round`、`sqrt` | 结果为 `f64`。`round` 遇到正好一半时取偶，`sqrt` 对负数返回 `NaN` |
| `sin`、`cos`、`tan`、`asin`、`acos`、`atan`、`atan2` | 角度使用弧度，双参数反正切按 `atan2(y, x)` 传参 |
| `exp`、`exp2`、`expm1`、`log`、`ln`、`log2`、`log10`、`log1p` | `log` 和 `ln` 都取自然对数。接近零时可用 `expm1` 和 `log1p` 减少精度损失 |

浮点运算接受 `i32`，使用 `i64` 时要显式转换。`min` 和 `max` 传播 `NaN`，比较零时把负零排在正零之前。`clamp` 保留与边界相等的输入，拒绝含 `NaN` 的边界。

字节码和原生程序复用生产版的[初等函数实现](../src/stdlib/elementary.S)。只有调用数学函数的原生程序才嵌入数学服务，运行时无需动态链接数学库。

### 正则与数值计算

两种后端均支持 [`std.regex`](regex.md) 的 6 个函数和 [`std.numeric`](numeric.md) 的 11 个函数。下面的程序从含表情的文本中提取车票编号，并计算编号的平均长度。

```jx
import { compile, findAll } from "std.regex"
import { mean } from "std.numeric"

const ticket = compile("[A-Z]+-[0-9]+")
const hits = findAll(ticket, "🚆 JX-42 和 RX-7")
const lengths: i32[] = []
for hit in hits { lengths.push(hit.end - hit.start) }
print(hits[0].start, hits[0].text, mean(lengths))
```

输出为 `2 JX-42 4.5`。匹配区间按 Unicode 标量计数，左闭右开。未参与匹配的捕获组返回 `null`。与 `std.string` 同时使用时，可给同名的 `find` 和 `replaceAll` 起别名。

`compile` 返回可复用的不可变模式。相同模式文本分别编译得到不同对象。模式可打印为 `<regex>`，传入 `JSON.stringify` 会报错。需要反复匹配时，可在循环外编译一次。

数值计算先复制输入，返回新数组。矩阵乘法在处理器与操作系统支持 AVX2 且矩阵足够大时使用向量指令。频谱往返测试按误差判断，浮点末位可能与生产版 VM 略有差异。

原生后端按调用分别嵌入[正则服务](../compiler/host/regex_native.rs)和[数值服务](../compiler/host/numeric_native.rs)。临时缓冲区在调用结束时释放，显式编译的模式保留到程序退出。

无效模式、维度错误等异常可由 `try/catch` 捕获。原生程序申请临时内存失败时会输出诊断并退出。

生产版 Linux x86-64 默认 `jx build` 也能编译上面的示例。可以用 `for in` 遍历 `findAll` 返回的匹配和 `fft` 返回的实部或虚部数组。程序按引用计数回收返回值和已编译模式。

两种自举后端与生产编译器一样用 x87 `fsincos` 计算 `fft` 和 `ifft` 的旋转因子，种子 VM 则用 Rust 的 `sin_cos`。长度不是 2 的幂时，结果可能在最后一位不同，例如长度 97 的逆变换得到 `2`，种子 VM 得到 `1.9999999999999998`。自举版以生产编译器为准。

### 终端绘图

两种自举后端支持 [`std.tui`](tui.md) 的 `panel`、`beside`、`menu`、`gauge`、`chart` 和 `wireframe`。可编译[单帧仪表盘](../examples/tui_snapshot.jx)，向标准输出写入普通文本。

两种后端与生产版共用[布局和绘图代码](../src/stdlib/tui/render.rs)。原生程序按需嵌入[绘图服务](../compiler/host/tui_native.rs)。交互程序还会嵌入[终端服务](../compiler/host/screen_native.rs)。

两种自举后端也支持 `terminalInfo`、`openScreen`、`drawFrame`、`drawStyled`、`readEvent` 和 `closeScreen`。它们和默认 ELF 共用 [Linux 驱动](../src/stdlib/tui/driver.rs)。

完成上面的双后端复验后，可直接运行生成的仪表盘，也可以重新编译[交互示例](../examples/tui.jx)。在支持 ANSI 的终端里按方向键旋转，按 q 退出。

```sh
"$work/boot/native3" examples/tui.jx "$work/dashboard.jxe" --native
"$work/boot/jxb" link "$work/dashboard.jxe" "$work/dashboard"
"$work/dashboard"
"$work/boot/stage3" examples/tui.jx "$work/dashboard.jxb"
"$work/boot/jxb" run "$work/dashboard.jxb"
```

输出重定向后，示例只打印一帧。串口须预先配置并连接到标准输入输出。详见[交互与恢复条件](tui.md#终端与事件)。

### 时间与随机数

```jx
import { formatUtc, unixMillis, monotonicNanos } from "std.time"
import { RandomV1, secureI32 } from "std.random"
const start = monotonicNanos()
print(formatUtc(unixMillis()))
const stream = RandomV1(42)
print(stream.nextI32(), stream.nextF64())
const sample = secureI32()
print(monotonicNanos() - start)
```

| 接口 | 行为 |
| --- | --- |
| `unixMillis()` | 返回自 Unix 纪元起的毫秒数，类型为 `i64` |
| `monotonicNanos()` | 返回单调时钟纳秒读数，类型为 `i64`。两次读数相减可测量经过时间 |
| `formatUtc(millis)` | 返回精确到毫秒的 UTC 时间。支持公元 0001 至 9999 年，超出范围返回空字符串 |
| `RandomV1(seed)` | 可复现的模拟随机流。相同种子和调用顺序产生相同的 `nextI32()` 和 `nextF64()` 序列 |
| `secureI32()` | 从操作系统取得 4 字节，返回 `i32`。短读时继续填充，系统调用被中断时重试 |

两种后端共用生产版的 [UTC 格式化](../src/stdlib/time.jx)和[模拟随机流](../src/stdlib/random.jx)源码。每个内置源码模块只加载一次。只导入时钟或系统随机函数时无需加载它们。

时钟和系统随机源在执行调用时读取。原生程序直接使用 Linux 的 `clock_gettime` 和 `getrandom`，字节码运行时复用[生产版系统服务](../src/stdlib/system.rs)。读取失败可用 `try/catch` 捕获。

### 深比较

```jx
import { deepEqual as same } from "std.compare"
const a = {x: 1, ys: [2, 3]}
const b = {ys: [2, 3], x: 1}
print(a == b, same(a, b)) // false true
b.ys[0] = 4
print(same(a, b))         // false
```

`deepEqual` 比较数组的长度和元素，动态对象按键名匹配，区分缺失字段与 `null`。类与结构体要求实际类型一致，比较全部字段，包括隐藏组件。比较不会调用用户定义的 `equals` 或 `compareTo`。

缓冲区、租约、任务槽、票据和工作句柄只比较身份，不展开内部字段，与种子 VM 一致。闭包同样按身份比较。

标量采用严格相等语义。`i32` 可分别与 `i64`、`f64` 按数值相等。`i64` 与 `f64` 返回不相等。含有 `NaN` 的数组与自身深比较也返回 `false`。

每次最多检查 65,536 对值。根节点及再次遇到的同一对容器各计一次，已比较过的容器对无需重复展开。超限会抛出 `deep comparison limit exceeded`。

字节码运行时复用[生产版遍历算法](../src/stdlib/compare.rs)。[原生实现](../compiler/host/compare_native.rs)用显式栈和容器地址对表，遍历非空容器时申请临时内存，返回前释放。

### 块级清理

```jx
fn release(free:i32[], slot:i32) { free.push(slot) }
fn work(free:i32[], n:i32):i32 {
    const slot=free.pop()
    defer release(free, slot)
    errdefer print("回滚",slot)
    return slot%n
}

const free:i32[]=[5,7]
print(work(free,3),free) // 1 [5, 7]
```

调用 `work` 时先取出 7，计算返回值 1，再把 7 放回数组。将除数改成 0 后，先打印 `回滚 7`，再归还槽位。调用方的 `print` 不再执行。

| 时机 | 行为 |
| --- | --- |
| 登记 | 按书写顺序计算显式实参。全部成功后保存值。数组和对象保留引用，重新绑定原变量不会改换已保存的值 |
| 正常退出 | 离开块时逆序执行 `defer`，跳过 `errdefer`。清理函数的默认参数此时才求值 |
| 控制流 | `return` 先计算并检查返回值。循环跳转、提前返回、`switch` 贯穿只清理本次退出的作用域。每个模块在自身初始化结束时清理 |
| 运行错误 | 逆序执行尚未处理的两类动作。清理再次出错仍保留首个错误，继续处理其余动作。每个清理函数按自身是否成功决定是否运行内部的 `errdefer` |

清理目标可以是 `print` 或直接调用的函数，包括通过别名导入的函数。只支持位置实参。需要成对接收结果的标准库调用应包装在函数内，例如在函数里写 `const _, err = writeStdout(text)`。

清理函数最多嵌套 16 层。同一块连续登记多条动作不增加嵌套层数。原生程序遇到内存池耗尽会直接退出，此时无法保证清理。进程被强制结束时也不保证清理。

参见[提前归还槽位](../examples/cleanup.jx)和[批量归还](../examples/bench/cleanup.jx)。

### 异常处理

实验编译器 `jxc` 生成的 Linux x86-64 原生程序和 JXB1 字节码支持 `try/catch` 和 `throw`。生产版 [`jx` 的异常处理](manual.md#异常处理)沿用相同的语法和清理顺序。

```jx
fn checkCount(n: i32): i32 {
    errdefer print("回滚")
    defer print("释放资源")
    if n < 0 { throw "数量不能为负" }
    return n
}

try {
    print(checkCount(-1))
} catch (err) {
    print("输入错误", err)
}
print("继续执行")
```

将示例保存为 `count.jx`。完成[两种后端复验](#同时复验原生字节码及诊断)后，在同一个终端运行以下命令。

```sh
"$work/boot/native3" count.jx "$work/count.jxb"
"$work/boot/jxb" run "$work/count.jxb"
```

运行时依次输出以下四行。函数里的两项清理都在调用方收到异常前完成。

```text
释放资源
回滚
输入错误 数量不能为负
继续执行
```

| 场景 | 行为 |
| --- | --- |
| 主动抛出 | 在 `throw` 同一行写字符串表达式。传入其他类型会产生 `throw expects a string` 运行错误 |
| 兼容已有函数 | `throw(x)` 仍调用名为 `throw` 的函数。抛出时写 `throw x` 或 `throw (x)` |
| 捕获 | `catch (err)` 接收只读字符串，只在处理块内有效。处理块可用 `throw err` 再次抛出，交给更外层的处理器 |
| 异常传播 | 从出错点向外逆序执行尚未处理的 `defer` 和 `errdefer`，直到最近的处理器。后续清理失败不替换首错 |
| 正常离开 | `return`、`break` 和 `continue` 退出保护范围时先执行清理。清理失败会中断跳转，进入仍有效的处理器。已经跳过的动作不重放 |
| 恢复 | 捕获后不输出报错信息。处理块正常结束后继续下一条语句，之前的变量修改仍然有效 |
| 双变量返回 | 文件操作返回的错误不会自动触发 `catch`。需要传播时，先检查 `err != null`，再写 `throw err` |

当前没有 `finally` 或按类型筛选异常的语法。可用 [`defer`](#块级清理) 安排退出时的动作。编译错误、原生内存池耗尽及进程被强制结束无法捕获。两种后端的运行错误消息可能不同。

### 默认参数和类

函数、类构造器和实例方法可以按位置传参，也可以在位置参数后写具名实参。省略的参数使用默认值。显式传入 `null` 仍会检查参数类型。函数自然结束和空返回都会得到 `null`。

```jx
class Counter(value: i32 = 1) {
    add(step: i32 = 2) { value += step }
}
fn pick(x = 7) => x
const c = Counter()
print(c.add(), c.value, pick(), pick(null)) // null 3 7 null
```

类使用构造参数声明字段。支持别名、字段更新、方法调用、算术运算符和 `compareTo`。实例相等按身份判断。未初始化或未声明的类字段会报错。

### 单继承与方法重写

```jx
class Plan(base:i32, rate:i32=2) {
    cost(n:i32):i32 => rate*n
    bill(n:i32):i32 => base+cost(n)
}
class Peak(extra:i32) : Plan {
    override cost(n:i32):i32 => super.cost(n)+extra
}
const plans:Plan[]=[Plan(10), Peak(10, 5)]
for plan in plans { print(plan.bill(3)) } // 依次输出 16 和 21
```

`bill` 在父类中定义。第二次调用时，`cost` 选中 `Peak` 的重写。`super.cost` 从声明重写方法的类的直接父类开始查找，两次调用共享同一个 `this`。

| 写法 | 构造规则 |
| --- | --- |
| `: Plan` | 自动合并参数，依次为父类必选、子类必选、父类默认、子类默认。上例中 `Peak(10, 5)` 的 `rate` 为 2 |
| `: Plan(base, rate: 3)` | 只公开子类列出的构造参数。父类实参按书写顺序求值一次。直接转发的同名字段只保存一份 |
| `: Plan()` | 显式传入零个实参。上例中缺少必选的 `base`，编译失败 |
| `Peak { base:10, rate:2, extra:5 }` | 必须提供所有继承字段和自身字段，跳过构造转发和默认值 |

默认表达式保留声明模块中的名字绑定。重写可以省略 `override`，写出时须存在对应父类方法。参数名和必选位置须保持一致，省略类型标注时沿用父类的显式约束。

和生产版一样，继承链最多包含 64 个类。编译器拒绝继承环、重复字段和不兼容的重写。可运行[动物示例](../examples/inheritance.jx)和[电价计算](../examples/bench/tariffs.jx)。

### 接口与动态分派

```jx
interface Meter { sample(x:i32):i32 }
class Sum(total:i32=0) : Meter {
    sample(x) { total+=x; return total }
}
class Gain(gain:i32) : Meter {
    sample(x) => x*gain
}
const first=Sum()
const meters:Meter[]=[first, Gain(3)]
for meter in meters { print(meter.sample(x:4)) } // 4 和 12
print(first.total) // 4
```

接口按声明身份匹配。导入别名保留原来的身份。跨模块同名接口互相独立。只有显式列出接口的类和它的子类能通过检查，接口本身不能用来构造对象。

类可以同时列出一个父类和多个接口。每个接口方法都要声明参数类型和返回类型。实现时可以省略类型标注，参数名必须一致。缺少方法、默认参数不匹配、返回路径不完整或签名冲突会在模块初始化前报错。

父类的无类型方法可满足子类声明的接口。编译器为子类生成带参数和返回检查的转发方法，保留原父类的调用方式。通过接口调用时，接收者仍是同一实例。

动态数组 `Meter[]` 和定长数组 `[Meter;2]` 都能混放实现类。已绑定为 `Sum[]` 的数组不能改绑成 `Meter[]`。参见[多个接口](../examples/interfaces.jx)和[计量示例](../examples/bench/meters.jx)。

### 函数值与闭包

匿名 Lambda 可写成 `x => x + 1`、`(a, b) => a + b` 和 `() => 42`。带类型时用括号，例如 `(x: i32) => x + 1`。块体必须在各条正常路径上返回。对象表达式用括号包裹。

可直接调用 `(x => x + 1)(2)`，也可将 Lambda 传给 `fn apply(f, x) => f(x)`。实例只显示 `fn lambda {}`。见[示例](../examples/lambdas.jx)和[手册](manual.md#lambda-表达式开发版)。

数组中的 Lambda 可通过 `fs[i].call(x)` 调用。先求下标并检查边界，越界时不会求值实参。两个函数捕获同一个可变局部变量时，交替调用仍会读写同一份状态。

具名实参按所选 Lambda 的形参名绑定，允许各候选函数的声明顺序不同。同一调用点可混合返回标量、数组、记录和动态对象。参见[调用示例](manual.md#lambda-表达式开发版)。

```jx
interface Step { call(n:i32):i32 }
fn counter(start:i32):Step {
    return fn Step(n) { start+=n; return start }
}
const a=counter(10)
const alias=a
const b=counter(10)
print(a(1),alias(n:2),b(1)) // 11 13 11
print(a)                   // fn Step {}
```

显式接口闭包使用当前模块中仅有一个 `call` 方法的接口。可以写 `fn Step(n) => n+1`，也可以用 `fn Step from twice` 包装同文件里签名匹配的函数。

同一次调用创建的闭包共享被捕获的可变局部变量和参数。再次调用工厂函数会得到独立状态。捕获 `const` 不允许重新赋值。更新共享变量仍会检查类型和引用环。

局部回调可以使用位置或具名实参。通过字段、数组元素或导入的回调调用时，请写 `obj.handler.call(3)`。打印只显示接口名，`JSON.stringify` 拒绝编码闭包。

箭头函数支持多层嵌套和连续调用，例如 `const add = x => y => x + y` 和 `add(2)(3)`。即使只有最内层读取某个外层变量，中间层也会把同一个变量传给内层。不同层的同名参数各自独立。

显式接口闭包仍不能嵌套。类体或参数默认值中不能声明闭包，也不能捕获解构绑定。闭包参数须为普通必选参数。原生后端从进程内存池分配对象，频繁创建闭包会持续占用内存。

参见[账户示例](../examples/closures.jx)，存款和取款两个回调共享一个余额。

### 泛型类

```jx
class Stack<T>(items:T[]) {
    add(value:T):i32 => items.push(value)
    take():T => items.pop()
}
const pages=Stack([3,7])
const saved:Stack<i32> = Stack<i32>([])
saved.add(pages.take())
print(pages.take(),saved.take()) // 3 7
```

`Stack([3,7])` 与 `Stack<i32>([])` 生成同一类的两个独立实例。若显式传入同一个数组，两个实例仍然共享该数组。不同类型实参得到不同的名义类型。

| 范围 | 规则 |
| --- | --- |
| 类型实参 | 支持一个标量类型参数，可取 `i32`、`i64`、`f64`、`bool` 或 `string` |
| 推断 | 从构造参数 `T` 的字面量或 `T[]` 的数组元素推断。空数组、单独的变量和函数调用需要显式指定类型 |
| 求值 | 先按源码顺序求值，再按参数名排列。推断过程中不执行表达式 |
| 模块 | 模板仅在当前模块内使用。暂不支持导出、继承、自动组合和嵌套泛型 |

参见[泛型栈示例](../examples/generic_stack.jx)。需要标注变量并初始化时，`>` 与 `=` 之间请留空格。

### 标准集合

从 `std.collections` 导入集合，写明类型实参并用空参数列表构造。下面用队列依次取出水果名称，再按首次出现的顺序打印计数。

```jx
import { HashMap as Counts, Queue } from "std.collections"

const pending = Queue<string>()
for name in ["梨", "桃", "梨"] { pending.enqueue(name) }
const counts = Counts<string, i32>()
while !pending.isEmpty() {
    const name = pending.dequeue()
    counts.set(name, counts.getOr(name, 0) + 1)
}
print(counts.keys(), counts.values()) // [梨, 桃] [2, 1]
```

| 类型 | 约束与行为 |
| --- | --- |
| `Map<K,V>`、`Set<K>` | 也可写作 `HashMap`、`HashSet`。`K` 支持 `bool`、`i32`、`i64` 和 `string`，`V` 还支持 `f64` |
| `Stack<T>`、`Queue<T>`、`Vector<T>` | `T` 支持上述五种标量。分别提供后进先出、先进先出和按下标访问 |
| 快照 | `Map.keys()`、`Map.values()` 和 `Set.values()` 返回按插入顺序排列的新数组，后续增删不会改变已有快照 |
| 跨模块 | 相同集合和类型实参共用一个类型，导入别名也适用。每种不同的具体集合类型占用全图 64 个模块名额中的一个 |
| 内部存储 | `print` 和 `JSON.has` 不暴露内部字段。`JSON.stringify` 不接受集合实例，可先取出数组快照 |

参见[集合示例](../examples/collections.jx)和[路线示例](../examples/vector.jx)。

### 自动组合

```jx
class Meter(n:i32=0) {
    add(step:i32=1) { n+=step; return n }
}
class Trip(start:i32, ...Meter(start) as distance) {
    read()=>this.distance.n
}
const t=Trip(10)
print(t.add(),t.add(step:3),t.read()) // 11 14 14
print(t,JSON.has(t,"distance"))      // Trip {start: 10} false
```

`...Meter(start) as distance` 为每个 `Trip` 创建独立的计数器。它不占用外层构造参数。外层参数绑定后先构造父类，再按声明顺序创建组件。组件实参可引用前面声明的参数。

| 场景 | 规则 |
| --- | --- |
| 方法转发 | `t.add()` 以组件为接收者，保留默认值、具名参数和解构。转发方法可以满足外层类声明的接口 |
| 名称冲突 | 同一类型重复组合时，每个组件都要有不同的别名。组件之间或组件与父类的方法重名时，由外层类显式定义该方法 |
| 访问范围 | 只有声明组件的类可以用 `distance` 或 `this.distance` 访问它。可更新组件的公开字段，不能替换组件本身 |
| 构造与检查 | 含组件的类和子类必须调用构造器。继承和组合的依赖路径最多 64 个类，禁止成环。运行时引用环检查也会遍历私有组件 |
| 打印与 JSON | 打印和 `JSON.has` 隐藏组件。`JSON.stringify` 遇到含私有组件的实例会报错，包括嵌套实例。需要导出时可显式选择公开字段 |

参见[双发动机示例](../examples/composition.jx)和[车队调度](../examples/bench/fleet.jx)。

### 类的全字段字面量

```jx
let calls = 0
fn next(): i32 { calls++; return calls }
class Ticket(label: string, id: i32 = next()) {
    show() => `${label} #${id}`
}
const label = "京都"
const t = Ticket { id: 7, label }
print(t.show(), calls)            // 京都 #7 0
print(Ticket("大阪").show(), calls) // 大阪 #1 1
```

`Ticket { ... }` 必须填全字段，支持字段简写和导入别名。字段表达式按书写顺序求值，实例按声明顺序保存字段。即使字段有默认值也不能省略。需要默认值时使用 `Ticket(...)`。

字段和方法不能同名。实例方法中的 `this` 表示接收者，可以写入 `this.id`，不能重新声明或赋值给 `this`。普通函数和模块仍可使用名为 `this` 的变量。

参数会遮蔽同名成员。默认表达式可以读取前面已初始化的参数。读取尚未初始化的参数或局部变量会报错。构造器默认值按模块和参数作用域解析，实例方法的接收者只在方法中可见。

编译器检查类和结构体的必需字段循环。例如 `class Link(next: Link)` 无法构造，`class Node(children: Node[])` 可以从空数组开始。非空定长数组也要求元素可构造，零长度数组允许递归类型。

### 运行时引用环检查

数组下标赋值、`push`、实例和动态对象的字段写入都会检查新值是否能沿已有引用回到写入目标。若能回到目标，程序会在写入前报错。多个容器可以共享同一子对象。

```jx
interface Node { count():i32 }
class Branch(children:Node[]=[]) : Node {
    count() => children.length
}
const b=Branch()
b.children.push(b) // array push would create a cycle
```

字节码运行时用集合记录已访问的容器。[原生检查](../compiler/host/graph64.S)用临时队列记录对象及其原始首字，遍历后恢复标记并回收队列。两者都只访问每个可达容器一次。

### 嵌套解构和具名实参

```jx
fn score({value: n}, [x, y]: [i32; 2], base: i32 = n + x, factor: i32 = y) => base * factor
let [a, b] = [3, 4];
[a, b] = [b, a]
print(score({value: 2}, [a, b], factor: 5)) // 30
for [x, y], i in [[1, 2], [3, 4]] { print(i, x + y) }
```

数组按位置解构，对象和结构体按字段名解构。声明和赋值都只求值一次右侧表达式。赋值会先读取全部成员，再依次写入。重复目标以最后一次写入为准。

| 位置 | 规则 |
| --- | --- |
| 声明 | `const` 只读，`let` 可写。块内解构声明会遮蔽同名外层变量，初始化前读取会报错 |
| 赋值 | 数组使用 `[a,b] = pair`。对象使用 `({x:a,y:b} = point)`。目标已有的类型约束继续生效 |
| 函数与方法 | 模式接收一个必选的位置实参。类型标在整个模式上。解构出的局部名字可用于后续参数的默认值 |
| `for in` | 每轮从当前元素解构，可另取索引。修改循环变量不会改变迭代位置 |

调用时先按源码顺序计算显式实参。运行时检查参数类型并解构，再计算省略的默认值。模式内部的名字不能作为实参标签。数组越界会报错，动态对象缺失字段返回 `null`。

数组和对象子模式可以交替出现，最多 64 层。编译器按读取顺序暂存每个叶子的值。任一子模式越界或类型不符时，赋值目标保留旧值。

`{old: x = 7, ...rest}` 只在缺少 `old` 时使用 `7`。数组用长度检查判断缺项，动态对象按键判断。显式 `null` 会保留。

`[first = 1, ...tail]` 和对象剩余项都会创建浅拷贝。`...` 后接一个名字，放在本层末尾。见[默认值与剩余项](manual.md#解构默认值和剩余项)。

见[嵌套解构示例](../examples/nested_patterns.jx)和[四路对照](rattle-jx.md#嵌套解构的独立对照)。

参见[迭代示例](../examples/iteration.jx)和[模块解构示例](../examples/modules/unpack.jx)。

### 动态方法的具名实参

```jx
class Left  { mix(x, y = 5, z = 0) => [x, y, z] }
class Right { mix(z, x, y = 9) => [x, y, z] }
fn call(obj) => obj.mix(z: 3, x: 2)
print(call(Left()), call(Right())) // [2, 5, 3] [2, 9, 3]
```

先求值一次接收者，再按书写顺序计算显式实参。运行时根据接收者的类选择方法，按该方法的参数名排列实参。上例中的 `y` 分别取两个类定义的默认值。

具名实参可以跳过中间的默认参数。显式传入 `null` 不会触发默认值。解构模式本身仍按位置传参。数组和字符串的内置方法只接受位置参数。

如果运行时找不到方法、参数名无效，或同一参数同时按位置和名字传入，显式实参的副作用会保留。此时不会计算默认值。参见[计数器](../examples/methods.jx)和[库存计算](../examples/bench/inventory.jx)。

### 结构体与类型化 JSON

```jx
struct Stop { name: string, minutes: i32 }
struct Route { id: i64, stops: Stop[] }

const route: Route = JSON.parse('{"stops":[],"id":9007199254740993}')
const name = "大阪"
route.stops.push(Stop { minutes: 30, name })
print(JSON.stringify(route))
// {"id":9007199254740993,"stops":[{"name":"大阪","minutes":30}]}
```

结构体字面量按源码顺序求值，按声明顺序保存和输出。支持字段简写、模块导入别名和字段更新。即使字段相同，不同声明的结构体也不能互换。

在带类型的变量声明、函数返回、已知函数或构造器实参、结构体字段中，直接调用 `JSON.parse` 可以绑定嵌套结构体和结构体数组。缺字段、多字段或字段类型错误都会失败。

先把解析结果存入无类型变量，再赋给结构体变量会失败。通过 `std.json` 导入的解析函数返回动态值。完整示例见 [json.jx](../examples/json.jx)。

### 动态对象

```jx
import {has as exists} from "std.json"
const n = 3
const row = {n, note:null}
const {n:count, missing} = row
print(count, missing, JSON.has(row,"note"), exists(row,"missing")) // 3 null true false
const alias = row
alias.n++
alias.extra = 42
print(row) // {n: 4, note: null, extra: 42}
```

对象支持字段简写、解构声明和解构赋值。读取缺失字段返回 `null`，不会添加键。追加字段保持插入顺序，更新已有字段保留位置。键查询按字符串内容比较。

### 数组和动态对象展开

`[0, ...items, 1]` 会在计算后续表达式前复制数组元素。`{...config, port: 8080}` 逐键合并，覆盖已有值时保留键的原始位置。

字节码和原生编译器对展开项执行相同的类型检查。空数组和空对象都可展开，显式 `null` 作为属性值会保留。见[展开示例](../examples/literal_spread.jx)。

### 函数剩余参数和调用展开

`fn sum(...values: i32[])` 可以接收 `sum()`、`sum(1, 2)` 或 `sum(1, ...items)`。普通函数跨模块导入和改名后仍保留参数信息。

展开时逐项求值并立即复制。固定形参按展开后的数量绑定，缺少的可选形参在函数内求默认值。剩余参数每次调用都会得到新数组。

见[调用示例](../examples/variadic.jx)和[参数规则](manual.md#函数剩余参数和调用展开)。

### 可空标量和逻辑赋值

`?T` 使用已有的 `null` 和标量表示。参数、赋值和返回值仅在非空时执行标量类型检查。编译器在条件分支、短路表达式和提前返回后检查可空值的使用，见[收窄规则](manual.md#可空标量)。

自举编译器按导入别名保留函数签名和可空变量信息。导入的 `let` 在调用方只读，原模块仍可修改它。函数调用会使之前对该变量的判空失效。参见[跨模块判空](manual.md#跨模块判空)。

对省略返回类型的顶层函数，自举编译器在生成指令前先检查返回路径。当被调用方的结果发生变化时，只复查依赖它的声明。前向调用和相互递归共用这个流程。参见[返回值推断示例](manual.md#省略函数返回类型)。

回调和数组本身可以直接使用。编译器会分别记录回调的返回值和数组元素是否可空，在调用或下标读取时检查。两套编译器使用同一顺序更新推断结果，避免递归函数反复改变判断。

自举编译器按数组来源和下标层数追踪别名。模块初始化期间写入可空元素后，会重新检查依赖这些全局数组的函数。显式元素类型的约束保留在写入处。参见[数组写入与别名](manual.md#数组写入与别名)。

普通函数会为每个无类型标注的数组形参记录到可空元素的最短下标距离。函数体内重新绑定形参不会改变原来数组的身份。调用方按位置或名称匹配实参，完成参数求值后更新别名。

若写入的标量也来自无类型形参，分析器会依次假定一个形参可空，并复用原有的分支收窄和赋值检查。只在该假设下出现的写入，同时记录来源形参和目标形参。

调用时按源码顺序保存每个实参的可空状态和数组来源，再按位置或名称匹配形参。显式传入 `null` 也算已提供实参。

编译器在声明模块中分别记录默认表达式的可空来源、数组别名和写入。调用时按声明顺序补齐省略项。显式传参跳过对应的默认表达式，保留其他省略项的影响。

调用展开会保留每个操作数求值时的标量状态和数组来源。直接展开的字面量逐项匹配。定长数组只记录长度和元素状态，分析器仅匹配固定形参和写入涉及的剩余参数位置。

无类型标注的剩余参数按首层下标选择实参。写入共享子数组时，传给调用方的下标距离减一。动态下标覆盖所有可能的剩余实参。

替换本地槽位时先保存右侧引用，已取出的旧引用仍指向原数组。只有所有可达分支都替换了同一槽位，后续才排除原引用。参见[剩余参数中的共享数组](manual.md#剩余参数中的共享数组)。

再次展开 `...rows` 时，固定形参可以按位置取行。转发给另一组剩余参数时，起点对齐才保留下标。错位时合并可能的来源，避免递归调用反复产生新的下标。

写入值也可以来自剩余参数。编译器只对读取过的下标逐一假定其值可空，并分别记录来源和目标位置。即使两者属于同一个形参，也会按位置独立匹配。

替换槽位时，分析器保存右侧标量的可空状态。合并分支时，保留所有可达的替换值。参见[从剩余参数中取值写入数组](manual.md#从剩余参数中取值写入数组)。

长度未知时，分析器根据必选形参数量、已知实参数量和剩余参数的位置，计算每个操作数可能占据的范围。可能省略的形参同时保留默认表达式的影响。参见[展开数组传参时](manual.md#展开数组传参时)。

对于 `row = grid[0]`、`x = row[0]` 这样的连续默认值，每次下标读取都会减少到可空元素的距离。分析还会检查先前的实参和默认表达式是否改写了同一数组。

先解析返回值和后备值，再沿调用关系传递写入信息。发现新写入后，重新推断受影响的读取和返回值。递归调用中，已有的写入距离只会缩短。参见[通过函数改写数组](manual.md#通过函数改写数组)。

`&&=` 和 `||=` 先读取布尔值。跳过赋值时，字节码会同时丢弃已保存的接收者和下标。可运行 [nullable.jx](../examples/nullable.jx) 对照两种赋值。

### 逻辑短路和空值合并赋值

`a && b` 在 `a` 为假时跳过 `b`，`a || b` 在 `a` 为真时跳过 `b`。字节码和自举 ELF 都只检查实际求值的布尔操作数。

`items[key()] ??= make()` 只调用一次 `key()`。元素存在且为 `null` 时才调用 `make()`。可参考[示例](../examples/logic.jx)和[求值规则](manual.md#逻辑短路和空值合并赋值)。

### 可选链和空值合并

`row?.user?.name ?? "guest"` 会依次检查每个可选接收者。字节码和自举 ELF 都会跳过未选中的索引、方法实参和默认表达式。

[示例](../examples/nullish.jx)展示了混合数据的读取。括号边界、优先级和越界处理见[操作手册](manual.md#可选链和空值合并)。

### JSON 读写

原生和字节码路径都支持 `JSON.parse`、`JSON.has` 和 `JSON.stringify`，也可从 `std.json` 导入同名函数。

```jx
import {parse as decode} from "std.json"
const row = decode('{"a-b":1,"note":null}')
const key = "a-b"
row[key] += 2
print(JSON.has(row,"note"), JSON.has(row,"absent")) // true false
print(row.absent, JSON.stringify(row)) // null {"a-b":3,"note":null}
```

解析所得对象可按字符串键读写，普通对象字面量仍使用点号访问。解析所得数组可按下标读写，使用 `push` 或 `pop` 前需声明为 `T[]`。

`JSON.stringify` 返回 UTF-8 字符串。编码后修改原对象不会改变结果。

```jx
import {stringify as encode} from "std.json"
const row = {name:"京都", delay:null}
const snapshot = encode(row)
row.delay = 5
print(snapshot)            // {"name":"京都","delay":null}
print(JSON.stringify(row)) // {"name":"京都","delay":5}
```

对象按键插入顺序输出，仅含公开字段的类实例按字段声明顺序输出。两条路径都能解析并重新编码 `i64` 和有限 `f64`。普通打印把负零显示为 `0`，JSON 输出保留 `-0.0`。

原生程序可直接对解析所得的 `i64` 做整数运算。`i64` 和 `f64` 混合比较前需显式转换。

输入和输出各限 16 MiB，最多嵌套 64 层、访问 262,144 个值。编码共享子树按每次展开计数。解析拒绝解码后重复的键，语法错误报告从零开始的 UTF-8 字节偏移。

[原生编码器](../compiler/host/json64.S)直接遍历带标签的值，与生产版共用[转义和整数格式化代码](../src/machine/x64/json_scalar.S)。[字节码编码器](../compiler/host/json.rs)复用 VM 的转义规则。

JXB1 的 `object n` 消耗按源码顺序排列的 n 对键值，返回一个新对象。`required` 和 `exact` 分别检查解析对象的必需字段和字段总数。

`method mix 3 :z,x` 表示三个显式实参中，首个按位置传入，后两个依次名为 `z`、`x`。方法头以冒号引出声明顺序，`-` 代表只能按位置传入的模式。`record` 用于构造普通结构体。

`new m0.Peak:m0.Plan` 按从子类到父类的顺序列出类型。`method cost 1` 按实例选择实现，`method #m0.Plan.cost 1` 在同一实例上直接调用指定的父类方法。

`new m0.Sum:@m0.Meter` 表示实例实现了 `Meter`。带 `@` 的接口标识只参与类型检查，方法实现从具体类及其父类中查找。

`defer target n` 和 `errdefer target n` 把栈顶的 n 个实参交给清理动作。`leave n` 在正常退出时取出最近登记的 n 条记录。字节码加载器核对分支汇合点的操作数和清理记录数量。

`protect pc` 在空操作数栈上登记处理器，正常退出用 `leave` 移除。异常路径会先移除该处理器，再携带一个错误字符串跳到 `pc`。`throw` 消耗一个操作数并开始传播。

`omit` 标记调用中跳过的参数槽。它仅供调用约定使用，与显式传入 `null` 有别。`uninitialized` 在程序实际访问未初始化的局部绑定时抛出异常。

`raise` 只在执行到相应的默认表达式时报告未绑定的名字。数组的 `guard` 操作数包含元素类型和长度。更新编译器时，请从同一版源码重建 `jxb` 和 JXB1 字节码。

旧源码的 `undefined` 表达式会报错。含旧空值指令的 JXB1 文件需要从更新后的源码重新生成。

### 原生字符串

接着运行下面的示例。第一行输出 `3 8 🙂 2 231`，分别对应标量数、字节数、第二个标量、`A` 的位置和第一个字节。第二行输出 `[甲, A] 甲/A`。

```sh
cat > "$work/text.jx" <<'JX'
import { utf8Length, utf8ByteAt } from "std.unicode"
import { find, split, replaceAll } from "std.string"
const s = "甲🙂A"
print(s.length, utf8Length(s), s[1], find(s, "A"), utf8ByteAt(s, 0))
print(split(s, "🙂"), replaceAll(s, "🙂", "/"))
JX
env -i "$work/boot/native2" "$work/text.jx" "$work/text.jxe" --native
"$work/boot/jxb" link "$work/text.jxe" "$work/text"
env -i "$work/text"
```

字符串记录标量数、字节数和 UTF-8 内容。`.length`、索引、`slice(start,end)`、`indexOf` 和遍历均以 Unicode 标量计数。切片不含结束位置。组合字符可能占多个标量。

支持字符串拼接、内容判等、模板插值、`String` 和 `std.ascii` 的全部五个函数。字符串排序不在语言支持范围内。

`std.string` 的 `find`、`split` 和 `replaceAll` 支持位置和具名参数。`find` 与 `indexOf` 一样返回第一个匹配位置，找不到时返回 `-1`，空查找串返回 `0`。

`isAscii` 检查整串。`codeAt`、`toUpper` 和 `toLower` 拒绝包含非 ASCII 字符的输入。`fromCode` 接受 0 到 127，包含空字符。

空分隔符把字符串分成单个标量。空查找串的替换会插入到每个标量之间及首尾。非空查找串只匹配互不重叠的片段。字符串查找和切片需要扫描 UTF-8 数据，反复按位置取字符可能比一次遍历慢。

### 字节序和 UTF-8 校验

两种后端均支持 `std.bytes` 的 9 个函数。编译器内置[同一份 JX 源码](../src/stdlib/bytes.jx)。首次导入占用一个模块名额，后续导入复用该模块。`./std.bytes.jx` 仍指向本地文件。

```jx
import { toU32BE, readU32BE, isValidUtf8 } from "std.bytes"
const packet = toU32BE(4294967295)
print(packet, readU32BE(packet, 0)) // [255, 255, 255, 255] 4294967295
print(isValidUtf8([231, 148, 178]), isValidUtf8([231, 148])) // true false
```

| 操作 | 输入与结果 |
| --- | --- |
| `isValidUtf8(bytes)` | 空数组有效。元素超出 0 到 255、截断、多余的延续字节、过长编码、代理码点或超过 U+10FFFF 时返回 `false` |
| `readU16BE`、`readU16LE` | 从 `i32[]` 的指定偏移读取两个字节，返回 `i32` |
| `readU32BE`、`readU32LE` | 从指定偏移读取四个字节，返回 `i64` |
| `toU16BE`、`toU16LE`、`toU32BE`、`toU32LE` | 检查数值范围，返回新的 `i32[]`。后缀 `BE` 表示大端，`LE` 表示小端 |

`u8(x)` 和 `u16(x)` 返回 `i32`，`u32(x)` 返回 `i64`。三者拒绝负数、超出位宽的整数、非整数及非有限值。读取越界或所读字节超出范围也会抛错，可用 `try/catch` 处理。

### 原生数组

下面的例子会输出 `[11, 21, 10, 20] 4`。遍历开始时记录数组和初始长度。每轮读取当前位置的最新元素，追加不会扩大本次迭代范围。原数组扩容后，别名仍指向同一数组。

```jx
const xs: i32[] = [10, 20]
const alias = xs
for value, index in xs {
    xs[index]++
    xs.push(value)
}
print(alias, xs.length)
```

数组字面量可以直接按下标读写。首次绑定到 `T[]` 或 `[T; N]` 时，运行时检查已有元素，逐层校验嵌套数组，并保存约束。空数组也会保留元素类型。

| 操作 | 行为 |
| --- | --- |
| 定长数组 `[T; N]` | 长度必须等于 N，允许替换元素 |
| 动态数组 `T[]` | 允许 `push` 和 `pop`。新元素也要通过类型检查 |
| 别名 | 所有别名共享约束。换用不兼容的元素类型或数组种类会报错 |
| 遍历 | 能读到尚未访问位置的新值。若数组缩短到当前下标或更短，遍历结束 |

类实例、数组、动态字符串和装箱数值共用可读写、不可执行的低地址内存。需要分配的原生程序先用 `mmap` 映射 1 MiB。空间不足时，运行时用 `mremap` 原地扩展到能容纳本次分配的整 MiB 大小。

文件服务与 JSON 编解码器共享同一份内存池边界。读取文件时按实际读到的字节数扩展结果空间。文件读取和 JSON 解析另有短期工作区，也计入进程地址空间。

原生程序读取普通文件时，临时缓冲区从最多 64 KiB 开始，按需翻倍到读取上限加一个字节。标准输入在读取前一次性申请缓冲区，避免扩容失败时已消费部分输入。

运行时不会搬动整块映射，以保持已有对象地址有效。映射末端受 2 GiB 地址边界约束。若后方无连续空间、系统拒绝申请或映射将越界，程序报告 `native arena exhausted` 并退出。

数组描述符占 24 字节，保存长度、容量、数据指针、元素检查函数和长度约束，每个元素占 8 字节。空数组首次追加时分配 4 个槽，后续按容量翻倍。缓冲区在内存池末端时原地扩容，否则搬移元素，所有别名仍指向同一个描述符。

模板先求值所有插值表达式，再分配临时数组。后面的插值含调用时，前面的数组或对象在求值后立即转成字符串，避免被后续调用改写，与种子 VM 一致。生成最终字符串后，将结果移到临时数组的起点，回收本次转换的临时空间。普通字符串和已搬移的旧缓冲区仍会占用空间直到进程退出。

索引越界、空数组弹出或分配失败会报错退出。标量程序无需为数组保留内存。

原生程序的打印和 `String` 转换在进程栈上递归，每层约 40 字节；字节码运行时改用堆上的显式栈。种子 VM 不限制显示深度；自举字节码和原生程序都最多展开 65,536 层嵌套的数组或对象，超出时报告可捕获的 `display depth limit`，不会耗尽栈空间。

索引非数组、给字符串下标赋值和 `for in` 遍历非数组的错误文本与种子 VM 相同。`std.resource` 和 `std.task` 由 JX 实现，参数类型不符时同样报告 `read expects a buffer lease and an i32 index` 这类信息，而非形参守卫的 `expected s1.Lease`。

未知名称在编译时报错，与生产编译器一致。与种子 VM 和生产编译器一样，先检查成对结果的绑定，再按顺序检查模块级代码，最后检查函数、方法和闭包体；调用先检查实参再检查被调用的名字。调用写作 `unknown function 'f'`，其他读写写作 `unknown variable 'x'`，与种子 VM 用词相同。可空检查对普通变量报告 `nullable 'n' requires a null check or ?? fallback`。字节码运行时的运算错误与种子 VM 相同：位运算报告 `bitwise operators require integer operands`，字符串与非字符串相加报告 `string concatenation requires two strings; use String(value)`，其他非数值操作数报告 `expected a number`，定长数组长度不符报告 `expected array of length 2, got 1`。`JSON.parse` 的目标是类或接口时，与生产编译器一样在编译时报告 `JSON.parse requires a plain struct target`。

`jx check` 和 `jx build` 在编译时拒绝的程序，自举版同样拒绝，即使 `jx run` 因所在分支或函数从未执行而不报错。例如只检查了另一个结果的错误就读取 `runProcess` 的状态码，生产编译器和自举版都报告 `unchecked result 'code'; check its error against null first`，`jx run` 则照常运行。

未捕获错误的文本按种子 VM 转义控制字符：制表符、换行和回车写作 `\t`、`\n`、`\r`，其他 C0、C1 控制字符和 DEL 写作 `\u{1b}` 这类形式，反斜杠和其他字符原样输出，抛出的字符串因此无法伪造终端输出。`catch` 收到的仍是原始文本。初始化前读写全局变量报告 `cannot access 'x' before initialization`；函数在声明执行前给全局变量赋值时，先求值右侧再报错。

与种子 VM 一样，编译时检查运算符方法的形状。运算符须恰好有一个必填形参，否则报告 `operator requires exactly one required parameter`。每条路径都须返回非空值，否则报告 `operator must return a value on every path`。方法带剩余形参时报告 `rest parameters require a free function`。导入未知标准模块报告 `unknown standard module 'std.x'`。`std.device`、`std.modbus`、`std.log`、`std.crypto` 和 `std.compress` 与生产编译器一样报告 `std.log requires the VM`。

调用局部变量报告 `'h' is not callable`；形参保存的值不是回调时，求值实参后报告可捕获的 `value is not callable`。把函数、类、泛型类、结构体或接口的名字当作值读取或赋值时，运行到该处才报告可捕获的 `unknown variable 'f'`；普通赋值先求值右侧，复合赋值先读取。不带类型实参的集合名在编译时报告 `'Map' expects two type arguments`。读写不存在的属性报告 `property 'y' not found`。给常量赋值报告 `cannot assign to const 'c'`，给导入的名字赋值报告 `cannot assign to read-only import 'min'`。调用保存非函数值的模块变量时，先求值实参，再报告可捕获的 `unknown function 'h'`。返回借用的函数被内联后，仍按形参类型转换标量实参，`at(a, 1.0)` 的下标转为 `1`。

自增自减只接受数值，字符串报告 `expected a number`；`s += 1` 仍报告字符串拼接错误。范围的两端须是 `i32`，`0..2.0` 和 `0..i64(2)` 报告 `range endpoints must be i32`。按结构体解析 JSON 时，缺少或多出字段的错误写明结构体名，例如 `JSON.parse missing field 'Row.enabled'`。原生程序的 `udpSendTo` 字节越界仍报告 `expected byte in 0..255`，字节码与种子 VM 一样报告 `expected i32 bytes in 0..255`。

复合赋值和自增自减从不调用类的运算符方法。借用公式内、模块变量或元素借用期间的算术与比较也是如此。左操作数是类实例时报告可捕获的 `operator overloads are not allowed in updates or restricted borrow expressions`；数值和字符串照常运算。

类型守卫保留自举版用词：字节码报告 `expected i32` 或 `expected m0.P`，写明期望的类型；原生程序的守卫和运算错误统一报告 `native scalar type mismatch`。种子 VM 对应的是 `expected an in-range i32 integer` 和 `expected matching struct type`。

### 作用域借用与区间

两种自举后端都能运行[交换元素](../examples/borrows.jx)、[跨函数借用](../examples/borrow_calls.jx)和[交换区间](../examples/ranges.jx)。下面的例子展示如何检查区间自己的边界。

```jx
const a:i32[] = [10,20,30,40]
try {
    const p = &a[1..3]
    raw p[0] += 1
    print(p.length, raw p[1])
    raw p[p.length] = 99
} catch(e) {
    print(e, a)
}
```

```text
2 30
borrow range index out of bounds [10, 21, 30, 40]
```

| 时机 | 行为 |
| --- | --- |
| 创建 | `&a[i]` 与 `&a[lo..hi]` 只求值一次。即使未使用借用，也检查元素下标或区间端点 |
| 区间 | 左闭右开，`0 <= lo <= hi <= a.length`。空区间合法，长度为零，没有可读写元素 |
| 访问 | 先检查相对下标是 `i32` 且在区间内，再加起点。条件表达式只检查实际执行的分支 |
| 冲突 | 同名数组上能确定重叠的十进制字面量在编译时检查。动态下标和不同名称还要比较实际存储与范围 |
| 释放 | 借用结束后可再次借用或扩容。两个只读借用可以重叠，有写入时要求同时活跃的区间不重叠 |

[借用检查器](../compiler/loans.jx)在解析导入后处理局部借用和单语句辅助函数。普通具名数组的下标读写也与活跃借用比较。

#### 动态标量与解构

对局部变量 `x` 取 `&x` 时，如果类型无法静态确定，编译器会在创建借用和写回时检查实际值。允许 `i32`、`i64`、`f64`、布尔值和字符串。`null`、数组和对象不通过这项检查。

下例可用 `jx run`、默认 `jx build` 和两种自举后端运行。写入失败时，`x` 仍保留原值。最后一次调用在创建借用时就失败，因此没有打印 `read`。

```jx
fn replace(x, value) {
    try {
        const p = &x
        print("read", raw p[0])
        raw p[0] = value
    } catch(e) {
        print(e)
    }
    print("after", x)
}
replace(7, 9)
replace(1.25, 4294967296)
replace(4, [1])
replace(null, 2)
```

```text
read 7
after 9
read 1.25
after 4294967296
read 4
slot borrow requires a scalar value; use &array[index] for elements
after 4
slot borrow requires a scalar value; use &array[index] for elements
after null
```

独占借用期间，打印另一个容器也可能读到被借用的元素或字段。编译器会拒绝已知不允许的整体读取。对类型未知的读取，它在实际执行的分支上检查值，未选中的条件分支不会触发检查。

| 写法 | 行为 |
| --- | --- |
| `const p = &x` | 在块或函数内使用。即使后面不读 `p`，也检查 `x` 的初值 |
| `const [n] = values` 或 `const {value:n} = obj` | 解构得到的 `n` 可以正常读取，直接写 `&n` 会被拒绝。需要独立副本时可先写 `let x = n` |
| `for {value:p} in rows` | 每轮的 `p` 遮蔽外层借用。退出循环后，可以继续访问外层 `p` |
| `raw span[i]` | `i` 必须是 `i32`。先验证类型，再检查相对下标是否在区间内 |

第二次调用把未标注类型的 `x` 从 `f64` 改为 `i64`。显式类型声明仍然约束写入。四条执行路径的[逐项对照](rattle-jx.md#动态标量借用)还包括未使用的借用和失败后的原值。

#### 跨模块借用与函数调用

把下面两个文件放在同一目录。`slots.jx` 导出三个函数，分别选取元素、更新元素和读取元素。

```jx
export fn at(a: i32[], i: i32) => &a[i]
export fn add(p, n: i32) { raw p[0] += n }
export fn read(p) => raw p[0]
```

`main.jx` 通过别名使用借用。`p` 最后一次使用后，可以给原数组追加元素。

```jx
import { at as item, add as bump, read } from "./slots"

const a: i32[] = [10, 20]
{
    const p = item(a, 1)
    bump(n: 3, p: p)
    print(read(p))
    a.push(30)
}
print(a)
```

输出为 `23` 和 `[10, 23, 30]`。把 `a.push(30)` 移到 `print(read(p))` 之前，编译器会指出扩容冲突，并标出 `item(a, 1)` 所在的位置。

| 函数形式 | 自举检查规则 |
| --- | --- |
| 返回借用 | 首个位置参数指定具名存储。可选取字段、元素或半开区间。边界参数按声明顺序各用一次，返回值直接初始化借用 |
| 读取与写回 | 函数体只能用参数、常量和标量运算。调用方读取借用，传入数值，最多写回一次。写入函数必须单独调用，经典 `for` 的初始化和步进部分也算单独调用 |
| 命名参数 | 读写辅助函数按源码顺序求值，再按参数名匹配。即使函数体多次引用同一参数，实参也只执行一次 |
| 普通调用 | 元素、区间、字段或模块变量仍被借用时，拒绝无法证明安全的普通调用。函数局部标量的借用可跨过普通调用 |

[跨模块发货示例](../examples/bench/dispatch/main.jx)还展示了如何同时借用结构体字段和定长数组元素。

#### 字段借用和类型身份

同一结构体可以用不同名称导入。检查器按声明所在的模块和结构体名识别类型。两个模块即使都定义了字段完全相同的 `Pair`，也不能把其中一个传给要求另一个的借用函数。

把下面的声明存为 `pair.jx`。字段借用只支持具名结构体的 `i32` 字段。

```jx
export struct Pair { x: i32, y: i32 }
export fn left(v: Pair) => &v.x
```

下面是同目录的 `main.jx`。`A` 和 `B` 指向同一声明，两个参数可能引用同一个对象。

```jx
import { Pair as A, left } from "./pair"
import { Pair as B } from "./pair.jx"

fn adjust(a: A, b: B) {
    const p = left(a)
    b.x++
    raw p[0] += 2
}

const a = A{x: 1, y: 0}
const b = B{x: 1, y: 0}
adjust(a, b)
print(a.x, b.x)
try { adjust(a, a) } catch(e) { print(e) }
print(a.x, b.x)
```

```text
3 2
borrow conflict: field write conflicts with exclusive write borrow of 'a.x' at 5:15
3 2
```

第一次调用修改两个不同的对象。第二次调用在 `b.x++` 之前发现冲突，两个对象的值都保持不变。改为写 `b.y` 则不会与 `a.x` 的借用冲突。

| 情形 | 检查方式 |
| --- | --- |
| `const b = a` 且 `a` 是不可变的结构体绑定 | 两个名字指向同一对象，可在编译时报告冲突 |
| 两个参数可能指向同一对象 | 在读取、写入或再次借用同一字段前比较对象身份。只读借用可以共享 |
| `a.x = raw p[0] + 1` | 如果这是 `p` 的最后一次使用，先读借用再写回字段 |
| `a.x += raw p[0]` | 先读旧字段。如果 `p` 独占该字段，这次读取会冲突 |
| `n = raw p[0] + 1`、`a[0] = raw r[0] + 1`、`a[raw r[0]] = 7` | 变量和数组元素同样适用：右侧和下标先求值，写入发生在最后一次使用之后 |
| `n += raw w[0]` | 先读旧值。如果 `w` 独占 `n`，报告 `read conflicts with exclusive write borrow` |
| 块内局部变量与外层借用同名 | 块内按局部变量解析。离开作用域后恢复外层借用 |

数组借用函数声明的类型也要匹配。参数 `[i32; 2]` 只接受同长度的定长数组。即使当前元素个数相同，也不能传入 `i32[]`。

#### 循环中的最后一次使用

[控制流分析](../compiler/loanflow.jx)从每次使用向前查找能到达它的路径，在借用声明处停止。同一个循环体每轮创建的借用互相独立。循环外创建的借用可能跨轮有效。

```jx
fn grow(a:i32[], b:i32[]) {
    const p = &a[0]
    for i in 0..2 {
        print(raw p[0])
        b.push(i)
    }
    a.push(9)
}
const a:i32[] = [7]
const b:i32[] = [7]
try { grow(a, a) } catch(e) { print("conflict", a) }
grow(a, b)
print(a, b)
```

```text
7
conflict [7]
7
7
[7, 9] [7, 0, 1]
```

第一次调用中，下一轮仍会读取 `p`。`b` 与 `a` 指向同一数组，第一次 `push` 就会抛错。第二次调用传入两个独立数组，内容相同也可以扩容。退出循环后，`a.push(9)` 可以执行。

| 路径 | 判断 |
| --- | --- |
| `continue` | 经典 `for` 先经过步进表达式，`while` 和 `do…while` 回到条件 |
| `break` 或 `return` | 这条路径不会回到下一轮。`break` 后还要检查循环外是否使用借用 |
| 已知单轮 | 数组字面量或简单非负十进制范围能确定至多一次迭代时，分析不添加回到循环体的边 |
| `try/catch` | 保护块内的操作可能转入错误处理。无法证明清理期间借用安全时，编译器会拒绝 |
| `push`、`pop` | 可识别的同一不可变数组别名在编译时检查。动态别名在接收数组求值后、实参求值前比较实际存储 |

即使借用的是空区间，活跃期间也禁止改变同一数组的长度。若 `b.push(args.pop())` 因别名冲突被拒绝，`args` 仍保留原有元素。

借用代码会使用下标检查 `guard #loanIndex` 和动态标量检查 `guard #loanScalar`。运行 JXB1 时请用同一份源码构建的 `jxb`。旧运行时无法识别新检查。原生 ELF 自带检查逻辑。

自举检查仍是子集。一般函数的副作用采用保守判断，无法推断任意函数是否只读。它不能证明任意嵌套容器之间是否共享对象。完整类型约束和复杂别名仍需用生产版 `jx check` 复核。

在仓库根目录完成双后端复验后，可追加[独立行为对照](rattle-jx.md#复现)。

```sh
python3 -IB tools/observable_probe.py "$seed" --jxc "$work/boot/native3" --jxb "$work/boot/jxb" --borrows
```

## 字节码编译器的构建过程

| 阶段 | 输入与输出 | 依赖 |
| --- | --- | --- |
| 运行时 | 用 `rustc` 构建一次 [jxb](../compiler/host/main.rs)，负责加载、执行和封装字节码 | Rust 与 musl 目标 |
| 第 0 代 | 原 `jx` 运行 [compile.jx](../compiler/compile.jx)，编译其自身和所有依赖，生成 `stage1.jxb` | 已有 JX VM |
| 第 1 代 | `jxb link` 将运行时、字节码和长度信息封装成静态 ELF。运行 `stage1` 生成 `stage2.jxb` | 第 1 代编译器和 JX 源文件 |
| 第 2 代 | 用相同运行时封装 `stage2`，再由它编译自身，生成 `stage3.jxb` | 第 2 代编译器和 JX 源文件 |
| 对照 | 逐字节比较三代字节码和三代 ELF。分别用第 1、2 代构建同一批正反例 | [复验脚本](../tools/selfhost.py) |

`stage1` 到 `stage3` 各自封装了 JXB1 解释器。词法、语法、模块解析和代码生成逻辑由 JX 实现。脚本还对照这两条路径生成的编译器字节码和原生镜像。

可手动复现编译链。以下命令接续上面的 `seed` 和 `work`。

```sh
host="$work/boot/jxb"
src=compiler/compile.jx
"$seed" run "$src" -- "$src" "$work/a.jxb"
"$host" link "$work/a.jxb" "$work/a"
env -i "$work/a" "$src" "$work/b.jxb"
"$host" link "$work/b.jxb" "$work/b"
env -i "$work/b" "$src" "$work/c.jxb"
cmp "$work/a.jxb" "$work/b.jxb"
cmp "$work/b.jxb" "$work/c.jxb"
cmp "$work/a" "$work/b"
```

## 编译与执行约定

| 文件 | 职责 |
| --- | --- |
| [lexer.jx](../compiler/lexer.jx)、[parser.jx](../compiler/parser.jx) | 按 Unicode 标量记录位置，生成有序语法树 |
| [collections.jx](../compiler/collections.jx) | 按类型实参展开内嵌标准集合模板，隔离内部字段和方法 |
| [generics.jx](../compiler/generics.jx) | 根据类型实参生成具体的类，只替换类型位置，保留源码诊断位置 |
| [arguments.jx](../compiler/arguments.jx) | 为构造器、具名调用和泛型推断计算统一的实参顺序 |
| [loanflow.jx](../compiler/loanflow.jx) | 记录分支、循环和异常路径，反向追踪每个借用的有效范围 |
| [loans.jx](../compiler/loans.jx) | 收集借用、检查冲突、保留求值顺序，生成区间边界和重叠检查 |
| [link.jx](../compiler/link.jx) | 解析相对路径和导入别名，检查可见性、循环依赖、参数个数、继承布局和重写签名 |
| [emit.jx](../compiler/emit.jx) | 分配局部槽位，解析字段和方法，生成控制流、类型检查、复合赋值与返回指令 |
| [machine.rs](../compiler/host/machine.rs) | 核验函数、分支和栈深度。用显式栈调用函数，复用返回约束兼容的尾调用帧 |
| [services.rs](../compiler/host/services.rs) | 提供所需的文件、命令行、标准流、数学、字符串及 Unicode 操作 |
| [task.jx](../compiler/stdlib/task.jx) | 管理槽位、票据、任务组、等待状态和结果所有权 |
| [scan.rs](../compiler/host/scan.rs)、[scan64.S](../compiler/host/scan64.S) | 分别连接 JXB1 和 Linux x86-64 的扫描与映射线程 |

每个模块上限 1 MiB，全图最多 64 个模块、4 MiB 源码。字节码产物最多 16 MiB，字节码调用栈最多 1,024 层嵌套调用，与种子 VM 相同。相对路径按词法归一，建议使用无符号链接的源码树。

导入错误与种子 VM 用词相同：路径须以 `./` 或 `../` 开头，扩展名只能是 `.jx` 或 `.proto`；找不到文件时报告 `cannot resolve import './absent' (/绝对路径/./absent.jx): No such file or directory (os error 2)`，循环导入列出各模块的绝对路径，缺少导出名报告 `module 'std.math' does not export 'missing'`。入口模块的错误前缀保留命令行给出的路径，其他模块使用绝对路径。种子 VM 按实际文件系统解析路径，`./dir/../dep` 要求 `dir` 存在；自举版只按词法归一。

单线程协程（`jx run 文件.jx --coroutines 入口名...`）是种子 VM 的实验功能，自举版不移植。生产编译器同样不支持：严格 AOT 拒绝 `yieldNow`，`jx build` 没有 `--coroutines` 选项。自举版在编译时拒绝 `yieldNow`、`awaitTask`、`cancelTasks`、`sleepMs`、`awaitStdinByte` 和 `awaitStdoutByte`，报告 `unknown function 'yieldNow'` 这类信息，与生产编译器一致。[`std.net`](network.md) 在协程之外的阻塞调用照常可用；隔离 VM 工作线程（`--isolated=N`）也只属于种子 VM。

字节码支持函数、类、默认参数、数组、模板、条件、`while`、`do…while`、三段式 `for`、范围与集合迭代、`switch` 和分支贯穿。结构体和嵌套数组使用与原生路径相同的类型标注。

此路径没有生产版完整的类型、借用和资源检查。并发支持后台扫描、映射、任务组、依赖调度和分区借用，标准库仍在移植。只处理可信代码和镜像，字节码检查不提供沙箱隔离。

## 与种子 VM 的一致性

自举版以种子 VM 为准；种子 VM 与生产编译器不同时，以生产编译器为准。复验对照五组程序：命令行测试中的程序、文档代码块、失败用例、多文件项目，以及运行命令行测试时收集的程序。

| 对照组 | 结果 |
| --- | --- |
| 命令行测试的正常程序 | 317 个输出全部与种子 VM 相同；另有 11 个生产编译器同样不能编译 |
| 文档代码块 | 114 个输出相同；另有 5 个生产编译器同样不能编译，1 个输出当前时间，每次运行都不同 |
| 失败用例 | 260 个中 255 个的错误文字相同，其余属于下表的例外 |
| 多文件项目 | 207 个正常程序输出相同，54 个失败程序的错误相同，其余 6 个属于下表的例外 |
| 收集的程序 | 正常程序 338 个输出相同；失败程序 736 个错误相同，其余属于下表的例外 |

| 例外 | 说明 |
| --- | --- |
| 只属于种子 VM 的功能 | 协程、隔离工作线程和工业模块，生产编译器同样不支持 |
| 类型守卫用词 | 保留 `expected i32`、`expected m0.P`，种子 VM 写作 `expected an in-range i32 integer` |
| 编译时报告的错误 | 与 `jx check`、`jx build` 一样在编译时报告，包括从未执行的函数中的错误；种子 VM 运行到该行才报告 |
| `fft` 最后一位 | 与生产编译器一样用 x87 `fsincos` |
| 运行时错误的位置 | 不带源码行列：字节码写作 `jxb: 函数名:指令号:`，原生程序只输出错误文字 |
| 原生程序的通用信息 | 守卫和运算错误统一报告 `native scalar type mismatch`，动态方法报告 `unknown method or wrong argument count` |
| 种子 VM 的内部调试格式 | 如 `already Struct(StructId(1))`，不仿照 |
| 路径归一 | `./dir/../dep` 按词法归一，不要求 `dir` 存在 |

## 实测

本机使用仓库内的基础表和 Rust 1.100.0 构建静态 musl 字节码运行时。三代原生编译器 ELF 均为 2,784,109 字节。

三代 JXB1 均为 1,372,320 字节，封装后各为 2,565,120 字节。

原生编译器 ELF 的 SHA-256 为 `1e6cb66b01dfe9e2dbc0e7015720e65b1e97de5044e73310eeeccdb08c0a1b9d`。

| 核验 | 结果 |
| --- | --- |
| 构建与运行 | 原生和字节码编译器各取第 1、2 代，用 51 个示例和 26 个测试程序分别构建 77 组字节码和 77 组原生程序。两代对应产物相同，输出与种子 VM 一致 |
| 工具链 | 原生前端对 27 份编译器源码和 5 组诊断的输出与种子一致。字节码格式化工具的预览与种子一致 |
| 原生格式化 | 三代原生编译器和第 2 代字节码编译器生成同一份 268,441 字节的格式化 ELF。验证写回、重复运行、短写、原文变化、权限和链接保护 |
| Lambda | 287 组运行用例在种子 VM、生产 ELF、自举字节码和自举 ELF 上输出一致。8 组非法输入的错误位置和消息一致 |
| Unicode | 对照 Rust 1.100.0，原生和 JXB1 的全部 1,112,064 个标量的三种分类和单字符转义逐字节一致。旧版 JXB1 宿主与 Rust 1.93.0 一致，两版有 12,986 个标量的输出不同 |
| 终端绘图 | 三代均生成相同的 79,108 字节 `tui-contract`，覆盖中文布局、控制字符、两种图表、旋转线框和错误捕获 |
| 终端交互 | 三代生成相同的 111,232 字节原生仪表盘。移走示例源码后，在原生与 JXB1 两条路径核验键鼠、窗口缩放、重定向与退出恢复 |
| 时间与随机数 | 三代均生成相同的 60,858 字节 `time-random` 和 6,382 字节 `clocks`。核对闰年、负时间戳、随机流重放和两种时钟的单位与范围 |
| 深比较 | 三代均生成相同的 96,672 字节 `deep` 和 6,851 字节 `deep-limit`。核对动态键、共享引用、类型差异、精确访问上限及异常清理 |
| 文本与字节 | 两种后端的三代编译器生成相同的 63,052 字节 `bytes-contract`。覆盖 UTF-8 边界、按标量查找、大小端往返、模块隔离和转换错误 |
| 正则表达式 | 三代生成相同的 40,285 字节 `regex-contract`。核验捕获区间、空匹配、替换引用、错误恢复和匹配数量上限 |
| 数值计算 | 三代生成相同的 76,901 字节 `numeric-contract`。核验统计稳定性、矩阵、采样和 3、31、97 点频谱往返 |
| 混合调用 | 两种后端的三代编译器生成相同的 95,909 字节 `mixed-library`。验证深比较、匹配区间求和与 JSON 编码失败后的复用 |
| 数学函数 | 三代原生和字节码编译器生成相同的 66,530 字节 `math-contract`。核验全部 32 个函数、求值顺序、类型错误、延迟清理和异常捕获 |
| 64 位整数 | 三代原生编译器生成相同的 18,220 字节程序 `wide`。对照种子 VM 验证整数边界、类型转换、移位、别名写入和 JSON 编码 |
| 浮点数 | 三代原生编译器生成同一份 61,142 字节的 `floating` 和 56,477 字节的 `mean`。验证舍入、负零、极值、非有限数、索引和命令行参数 |
| JSON 编码 | 三代编译器生成相同的 [10,498 字节 ELF](../examples/json_encode.jx)。删除源码后用新参数运行，输出与种子一致并通过 Python 解析 |
| JSON 解析 | 三代编译器生成相同的 [54,341 字节 ELF](../examples/json_read.jx)。删除源码后用新文件复验 Unicode、数字边界、64 层嵌套和错误诊断 |
| 结构体与数组 | 三代生成同一份 62,851 字节的 `records`。验证导入别名、求值顺序、递归布局和定长数组 |
| 解构和调用 | 三代生成同一份 26,023 字节的 `patterns`。验证具名实参求值、参数默认值、解构失败时的输出和两万次尾调用 |
| 动态方法 | 三代生成相同的 64,248 字节程序 `named-methods`。验证跨模块同名类、接收者求值、默认值、十万次尾调用及 10 组调用错误与副作用 |
| 类与作用域 | 三代生成相同的 66,782 字节程序 `class-literals`。验证导入别名、字段顺序、作用域、默认值和 9 组初始化失败 |
| 单继承 | 三代生成相同的 23,548 字节程序 `inherit`。验证跨模块默认值、重写、`super`、父类数组、具名转发和十万次尾调用 |
| 接口 | 三代生成相同的 15,961 字节程序 `contracts`。验证私有类型、继承转发、多接口调用、遍历中替换和缩短数组、十万次不同参数数量的尾调用 |
| 函数值与闭包 | 三代生成相同的 20,829 字节程序 `callbacks`。验证共享变量、作用域遮蔽、默认值、跨模块调用、尾调用和循环中的状态隔离 |
| 泛型类 | 三代生成相同的 55,792 字节程序 `generics`。验证五种标量、具名实参、参数与类型同名、捕获泛型实例 |
| 标准集合 | 三代生成相同的 155,345 字节程序 `containers`。验证跨模块别名、哈希扩容、删除压缩、含零字节的 UTF-8 键和数组快照 |
| 平台服务 | 三代原生和字节码编译器生成相同的 17,845 字节 `platform`。核验路径、目录、环境、进程编号、子进程参数上限和退出码 |
| 双变量错误处理 | 三代生成相同的 13,419 字节程序 `paired`。验证文件存在和缺失时的分支、循环、提前返回及闭包捕获局部副本 |
| 自动组合 | 三代生成相同的 65,068 字节程序 `compose`。验证私有组件、构造顺序、跨模块默认值、接收者身份、具名实参和十万次尾调用 |
| 引用环 | 三代生成相同的 52,438 字节程序 `graphs`。验证共享节点和弹出后的写入。原生程序在 8 MiB 限制下对 9 万个节点连续检查 12 次，数据保持完整 |
| 块级清理 | 三代生成相同的 12,700 字节程序 `cleanups`。验证实参求值、跨模块默认值、循环和分支退出、递归返回。另测 7 组错误、延迟设置退出码和标准输出写入失败 |
| 异常处理 | 三代生成相同的 66,151 字节程序 `exceptions`。按预期输出核验两种后端的捕获、重新抛出、清理首错、循环退出以及越界和空数组异常原文。另测未捕获异常只报告一次 |
| 作用域借用 | 两条路径验证元素、区间、单语句借用助手、异常清理和普通数组读写。另用独立模型核对 450 次区间组合、84 组控制流和 32 组字段访问 |
| 跨模块借用 | 验证改名导入、不同模块的同名函数、初始化次数、字段与区间借用、命名实参求值、普通调用限制和调用处的冲突位置 |
| 字段借用 | 验证菱形导入、不同模块的同名结构体、字段别名、标识符遮蔽、最后一次读取与复合写回 |
| 动态标量与解构 | 分别用直接传参和对象属性对照 8 种初值与 64 种读写组合，另测嵌套容器读取、惰性分支、模式绑定和循环遮蔽 |
| 借用与控制流 | 验证循环重入、内层重借、分支退出、同名变量、异常路径及通过别名增删数组元素时的求值顺序 |
| 诊断 | 274 组公共编译错误、58 组种子与两种后端均拒绝的类型、解构及引用环错误、6 组字节码运行错误，另测 6 组原生拒绝和 83 组原生运行错误 |
| 发布 | 拒绝坏跳转、栈下溢、汇合深度冲突、未知函数、损坏的 JXE1 和异常 ELF 布局，保留已有文件 |
| 改动验证 | 临时修改 JX 生成器，重建后两种路径的示例均多输出 `rebuilt` |

### 缓冲区、租约和同步交接

自举编译器支持下表中的同步操作。JXB1 和原生 ELF 都使用内置 JX 实现。句柄以身份比较，打印时隐藏存储和状态字段。

| 模块 | 已验证行为 |
| --- | --- |
| `std.resource` | 零初始化缓冲区，多个读者或一个写者，越界与权限检查，重复归还，延迟关闭 |
| `std.resource` | `transfer` 转交存储并使旧别名失效。`tryTransfer` 遇忙或已关闭时保留原句柄 |
| `std.task` | `slot`、`submit`、`pending`、`receive`、`cancel`、`status`、`shutdown`。旧票据不能取消后续投递 |

缓冲区可登记 `defer close(b)`。需要明确控制归还顺序时，给具名租约登记 `defer release(l)`，给任务槽登记 `defer shutdown(q)`。旧句柄上登记的清理不会影响新所有者。

### 租约和任务槽的自动清理

[编译器](../compiler/emit.jx)按导入目标识别 `borrowRead`、`borrowWrite` 和 `slot`，允许重命名导入。临时句柄一经创建就登记清理，后续实参或数组元素抛错时也能归还。

| 场景 | 归还租约或断开槽位的时机 |
| --- | --- |
| `read(borrowRead(b), 0)`、`submit(slot(), b)` | 操作结束后。若该操作登记为 `defer`，则保留到清理时 |
| 比较、`String`、模板插值、临时数组的 `.length` | 取得比较结果、转换文本或读出长度后。模板中的下一项能观察到归还结果 |
| `print(borrowRead(b), tryClose(b))` | 所有实参求值并打印后。这里先打印 `<lease> false`，下一条语句可以关闭缓冲区 |
| 块内的 `const`、未重新赋值的 `let`、数组字面量 | 编译器能证明句柄只在局部使用时，退出所在块即清理。支持直接别名、常量下标和嵌套块 |
| 遍历临时句柄数组 | 保留整个数组到循环结束。`continue` 保留下一轮所需句柄，`break` 退出循环后释放 |
| 返回直接用户函数调用 | 当帧内只剩自动清理且句柄没有传出时，先算完实参，再清理，最后调用目标函数。显式 `defer` 仍在调用返回后执行 |

例如下面的写租约经两个别名使用。退出块时自动归还，后续读取和关闭依次得到 `42` 和 `true`。

```jx
import {buffer, borrowWrite, write, borrowRead, read, tryClose} from "std.resource"
const b = buffer(1)
{
    const w = borrowWrite(b)
    const copies = [w]
    if true {
        const alias = copies[0]
        write(alias, 0, 42)
    }
}
print(read(borrowRead(b), 0), tryClose(b))
```

自动清理和显式清理按登记的逆序执行。函数返回句柄后，调用方可以在下文列出的条件下接手清理。无法追踪的别名仍需在使用结束后显式归还。

### 重新赋值时的句柄寿命

局部或模块级 `let` 直接绑定租约或任务槽时，编译器检查每次赋值的来源。若只从同类构造函数取得新句柄或赋值给自身，替换时会放弃变量对旧句柄的引用。

下例中，`q` 已指向新槽位，但数组还保留着旧槽位。块内打印 `queued true`，退出后打印 `discarded false`。票据可以观察状态，不会延长槽位的寿命。

```jx
import {buffer} from "std.resource"
import {slot, submit, status, pending} from "std.task"
let q = slot()
const ticket = submit(q, buffer(1))
{
    const copies = [[q]]
    q = slot()
    print(status(ticket), pending(copies[0][0]))
}
print(status(ticket), pending(q))
```

| 操作 | 结果 |
| --- | --- |
| 右侧求值 | 先算完右侧再替换。求值报错时保留当时的绑定，已经完成的嵌套赋值仍有效 |
| 局部别名和延迟操作 | 旧句柄保留到相关别名或清理动作退出。显式 `release` 和 `shutdown` 对所有别名立即生效 |
| 局部变量退出 | 清理当前值。模块级变量在初始化完成后仍可供本模块函数读取和替换 |

### 跨模块和闭包中的句柄

模块导出 `let` 绑定的句柄后，导入名只读。每次读取都取得定义模块的当前值。若先把旧值保存为局部别名，替换后仍可用该别名访问旧句柄。

例如将下面两段代码分别保存为 `pool.jx` 和 `main.jx`。块内仍能通过 `old` 看到旧槽位的投递，打印 `queued true false`。离开块后旧票据变为 `discarded`。

```jx
import {buffer} from "std.resource"
import {slot, submit, pending} from "std.task"
export let queue = slot()
export const ticket = submit(queue, buffer(1))
export fn reset() { queue = slot(); return pending(queue) }
```

```jx
import {queue as inbox, ticket, reset} from "./pool"
import {pending, status} from "std.task"
{
    const old = inbox
    reset()
    print(status(ticket), pending(old), pending(inbox))
}
print(status(ticket))
```

同一局部变量的多个闭包共享当前句柄。下面的闭包把读租约换到第二个缓冲区，旧缓冲区随即可以关闭。函数退出时归还最后一个读租约。程序依次打印 `0 true false` 和 `true`。

```jx
import {buffer, borrowRead, read, tryClose} from "std.resource"
interface Step { call(i: i32): i32 }
fn useBoth(a, b) {
    let r = borrowRead(a)
    const change = fn Step(i) { r = borrowRead(b); return read(r, i) }
    print(change(0), tryClose(a), tryClose(b))
}
const b = buffer(1)
useBoth(buffer(1), b)
print(tryClose(b))
```

编译器能确认局部 `const` 闭包只在当前作用域直接调用时，会安排退出清理。返回闭包、把它当值传递或从另一个闭包调用它时，保留当前句柄。后续替换仍会放弃旧引用。

### 调用方清理返回值

函数新建的租约和任务槽可以随数组或闭包一起返回。编译器能确定句柄的来源和存放位置，且调用方只在局部使用返回值时，会在调用方登记清理。跨模块导入和重命名同样适用。

下例每轮取回一个包含写租约的嵌套数组。`continue` 和普通块退出都会归还本轮租约，下一轮可以重新借用同一缓冲区。程序打印 `3 true`。

```jx
import {buffer, borrowRead, borrowWrite, read, write, tryClose} from "std.resource"
fn acquire(b) => [[borrowWrite(b)]]
const b = buffer(1)
for i in 0..4 {
    const a = acquire(b)
    if i == 0 { continue }
    write(a[0][0], 0, i)
}
print(read(borrowRead(b), 0), tryClose(b))
```

下面的闭包返回后，仍然持有读租约。块内打印 `0 false`。退出块时归还租约，最后打印 `true`。

```jx
import {buffer, borrowRead, read, tryClose} from "std.resource"
interface Reader { call(i: i32): i32 }
fn makeReader(b): Reader {
    const readers = [[borrowRead(b)]]
    return fn Reader(i) => read(readers[0][0], i)
}
const b = buffer(1)
{
    const lookup = makeReader(b)
    print(lookup(0), tryClose(b))
}
print(tryClose(b))
```

| 场景 | 处理方式 |
| --- | --- |
| 简单声明后无条件返回一次 | 识别直接创建的句柄、固定位置的嵌套数组和捕获这些资源的闭包 |
| 闭包改绑可变句柄 | 替换时放弃旧引用。清理闭包时读取当前绑定，归还最后一个值 |
| 返回值包含调用方传入的句柄 | 保留原所有者的权限。清理只针对能确认由本次调用新建的资源 |
| 直接或通过一串 `const` 别名原样返回 | 把清理责任交给最终局部使用它的调用方。支持跨模块改名和先调用后声明 |
| 传给未知函数、写入外部变量或被另一个闭包持有 | 不在当前块退出时提前释放。后续持有者需显式管理 |

例如，`fn relay(b) => make(b)` 和 `fn relay(b) { const x = make(b); const y = x; return y }` 都沿用 `make` 的清理方式。编译器按函数声明追踪来源。

把结果改成 `make(b)[0]` 或 `[make(b)]` 会改变访问位置。原清理方式不再适用。转交关系形成循环且找不到资源来源时，编译器也不会推断清理方式。

### 多条返回路径

下面的函数从两个缓冲区中选择一个借用。两条路径都把新建的租约放在数组的第一个位置，调用方可以用同一段代码清理。块内打印 `0 false`，退出后打印 `true true`。

```jx
import {buffer, borrowRead, read, tryClose} from "std.resource"
fn pick(a, b, first) {
    if first { return [borrowRead(a)] }
    return [borrowRead(b)]
}
const a = buffer(1)
const b = buffer(1)
{
    const v = pick(a, b, false)
    print(read(v[0], 0), tryClose(b))
}
print(tryClose(a), tryClose(b))
```

| 写法 | 清理条件 |
| --- | --- |
| 提前返回、嵌套 `if` 和 `else if` | 在创建局部资源前分支。各路径都返回，且清理位置和操作一致 |
| 条件表达式 `?:` | 条件只含简单值和运算，两个候选值可用同样的方式清理。清理时不会再次求值 |
| 分支返回闭包 | 比较闭包内的捕获字段、可变绑定和数组下标。外层局部变量的编号不影响字段位置 |
| 入口的 `if` 直接检查形参，两个分支各自只返回一个数组字面量 | 根据实际传入的条件选择清理动作，只清理选中分支新建的句柄。外部传入的句柄仍由原持有者管理 |

最后一条要求使用普通必选参数。位置实参和具名实参都可以，跨模块改名不影响判断。条件表达式只求值一次，后来改写原变量不会改变退出作用域时的清理操作。

转交函数可以调整参数顺序、计算条件或展开实参。生产版要求缓冲区和租约在首次展开前按位置传给必选参数。转交时可直接返回或经 `const` 别名原样返回。

提前返回和 `?:` 可以选择不同函数的结果。编译器须能确定每条路径的清理动作。即使两个数组层数相同，一个分支也可以新建租约，另一个分支借用已有租约。见[示例](manual.md#用布尔条件选择租约数组的层数)。

需要区分清理动作时，自举编译器用私有入口把返回值和清理编号一起转交。编号为零表示无需清理。调用方只看到原值。直接把临时数组中的租约交给 `read` 时，数组会保留到读取结束。

保存到外层变量的租约仍可在外层使用。转交带类型标注的回调时，各来源须保证相同的返回类型。无法确定来源的分支或循环调用不会套用其他路径的清理动作。

辅助函数如果只把必选形参放入数组字面量，例如 `fn wrap(r) => [[r]]`，返回值按借入处理。辅助函数单独放在未导入资源库的模块里也适用。

函数用一个 `const` 保存新建的租约并直接返回两层箭头函数时，编译器分别记录两层的捕获位置。

局部连续调用 `f(x)(y)` 时由外层负责清理。转交函数若用 `const f = make(b)` 后直接返回 `f(x)`，则由取得内层函数的一方负责清理。

返回箭头函数数组时，函数与数组均可先存入局部 `const`，再通过 `const` 别名转交。若回调只在本地读取捕获的租约，调用方离开作用域时会清理工厂内用 `const` 新建的租约。

多个回调共享同一租约，或同一回调在数组中出现多次，都只释放一次。分别创建的租约各自释放，作为参数借入的租约仍由原持有者管理。异常退出也遵循这些规则。

同一块或嵌套块内，工厂返回的闭包数组可互相复制元素，例如 `fs[i] = gs[j]`。数组和直接别名都用 `const` 声明。将工厂结果原样转交的辅助函数也能保留清理信息。

内层数组离开作用域后，外层数组仍能调用复制来的闭包。每轮循环和异常退出时也会检查剩余引用。已无数组和租约的记录会移除，后续循环不用反复扫描。

写入成功后，运行时检查所有相关数组和单独保存的闭包。最后一个持有者消失时才释放租约。下标越界或右侧求值失败不会改变原来的持有关系。

用 `const saved = fs[i]` 保存闭包后，即使原元素被覆盖，仍能调用 `saved` 或将它写回数组。退出声明它的块时，包括循环换轮和异常退出时，都会重新检查租约。见[手册示例](manual.md#lambda-表达式开发版)。

平坦的数组解构声明 `const [a, b] = fs` 分别保存两个闭包。直接写 `const [a] = make(b, d)` 时，未取出的闭包独占的租约随即释放。若解构越界，进入 `catch` 前会清理临时值。

`const [first, ...tail] = fs` 会把剩余回调复制到新数组。两个数组独立跟踪，覆盖任一数组的元素时，另一数组持有的回调仍能使用。空的剩余数组不持有租约。

默认项可以复用已有回调、按动态下标读取受跟踪数组，或使用不捕获这些数组和回调的箭头函数。只有缺项才求值，例如 `const [a, b = a] = fs`。

嵌套解构的外层模式与数组字面量逐层对应时，可以混用已有数组和工厂结果，例如 `const [[a], [b, ...tail]] = [fs, make(e, f)]`。也可以多次引用同一数组。

右侧各项从左到右求值一次，再执行解构和默认项。若后面的工厂参数抛错，先前工厂创建的临时租约会在进入 `catch` 前释放。

解构来源可以用条件表达式选择，例如 `const [a, ...tail] = flag ? fs : make(e, f)`。每个分支都要能匹配同一个模式。运行时只求值选中的分支，未选中的工厂不会创建租约。

局部 `let [a, b] = make(b1, b2)` 可用 `[a, b] = [b, a]` 交换回调，也可从受跟踪数组或新工厂再次赋值。默认项读取赋值前的绑定。若读取越界，旧绑定仍可用。

重新赋值后，仍有别名引用的回调会保留租约。用 `[a, ...tail] = make(e, f)` 替换剩余数组时，之前保存的数组仍指向旧元素。没有引用的租约会在写入全部完成后释放。

辅助函数可以先用局部 `const` 接收或解构多个工厂数组，经过局部声明和赋值后，最后返回一个数组元素或已保存的闭包。调用方接管所选闭包持有的租约，其他租约仍在辅助函数中清理。

默认项和最终返回值都可以用条件表达式选择回调，例如 `return flag ? fs[i] : gs[j]`。只有选中分支的下标会求值。条件和下标可以读取数组长度、比较回调或直接调用回调。

直接调用辅助函数时，编译器分别检查每个形参。例如 `fn pick(a, b) { print(a.length); return b[0] }` 只读第一个数组，返回的回调来自第二个数组。具名实参按参数名对应，仍按书写顺序求值。

只读调用结束后会清理临时数组。若函数只有一个出口，直接返回数组参数或其元素，调用方可以保留对应的数组或回调。替换循环中的回调时，旧回调仍有别名就继续保留它的租约。

辅助函数也可以改写数组元素，例如 `fn replace(fs, i, j) { fs[i] = fs[j] }`。写入成功后，编译器同时检查调用方的数组和别名，失去全部引用的租约随即释放。

写入越界或之后抛错时，旧元素保留原租约。辅助函数先保存旧回调、返回新元素或原数组，或者经另一层函数直接转交时，调用方只接管实际返回的租约。`defer` 中的调用同样适用。

递归或互相递归的辅助函数先假定每个普通形参只读，再逐个核对函数体，推翻假设的形参退出分析，直到其余形参一致。只读取数组、或把它原样传给同样只读的形参时，调用方仍按只读调用清理。把数组存入外部变量、返回数组或其元素的递归函数不适用。

块内 `const` 闭包可以读取同一块的工厂数组，例如 `const g = (i: i32) => fs[i].call(1)`。该闭包只能原地调用、比较或打印，闭包体不能返回数组或元素。数组和闭包在块退出时一起释放。传出、保存或经其他闭包转交时仍不自动清理。

把单个元素 `fs[i]` 或已保存的回调传给只读形参时，租约仍归原数组，调用后照常清理。

`for f in fs` 循环把每个元素借给循环体，可以调用、比较、打印或传给只读形参。循环体不能改写或重新绑定被遍历的数组，否则运行时清理看不到循环变量，编译器改为不自动清理。辅助函数内遍历形参同样适用。

类方法按名称在运行时分派。只有所有模块中同名的类方法都定义在当前模块、且都只读对应形参时，把数组、元素或已保存回调传给该方法才自动清理。内置方法 `push`、`pop`、`slice`、`indexOf` 和 `call` 不适用。其他模块的类有同名方法时，编译器按未知调用处理。

展开 `f(...fs)` 或 `f(...[fs])` 时，只有被调函数的全部形参都只读才自动清理，因为展开后的位置无法静态确定。剩余参数 `fn all(...gs)` 收到新建的数组。固定形参都是必选参数、且全部形参只读时，把元素传给剩余参数或展开到剩余参数都会自动清理。

被调函数全部形参只读时，也可以直接展开临时工厂结果，例如 `two(...make(b, d))`。编译器先按书写顺序把各操作数求值到局部槽，临时结果的租约在调用结束后释放，抛错时同样释放。放在 `defer` 中的展开调用，或被调函数有做算术的形参时，仍需手动管理。生产版后端无法编译展开回调数组和经剩余参数传递的未标注回调，这组用例只与种子 VM 对照。

这项跨函数分析限于能确定目标、只有普通必选参数的调用。闭包内改写数组、返回捕获数组的闭包、递归改写或返回元素都不适用。复杂解构和未知调用仍可能需要手动管理。

块内的 `const [a, b] = make(e, f)` 若每项都是普通名称、只在本作用域内使用，编译器先保存整个结果，再立即释放没有名称接收的租约，其余租约在离开作用域或解构失败时释放，与种子 VM 一致。工厂可返回租约或租约数组，也可以是直接写出的数组字面量。`let` 解构、默认值、剩余项和嵌套模式仍不自动清理。原生内存池在进程退出时统一回收。

把临时工厂结果、新建租约或含新建租约的数组字面量直接传给只读形参时，租约在调用返回后释放，抛错时同样释放。只读形参也可以是由普通名称组成的解构形参，例如 `fn look([a, c])`，只要各项只被读取、不被返回或保存。把块内持有的数组传给只读形参后，它仍在离开作用域时释放。被调函数返回元素、递归传递解构形参、方法调用和闭包调用仍不自动清理。

形参默认值新建的租约或任务槽归被调函数所有，例如 `fn f(b, l = borrowRead(b))`。只有默认值实际执行时才接管；调用方传入的值不受影响。租约在函数返回或异常展开时释放，早于调用方的 `errdefer` 和 `catch`，与种子 VM 一致。默认值可以是标准库句柄或返回租约的工厂。函数返回该形参、把它赋给其他名称后逃逸，或在后续默认值中复制它时，编译器不自动清理。

[生命周期回归](../tools/selfhost.py)覆盖 20 组局部清理、24 组重新赋值、12 组跨模块访问、16 组闭包捕获、30 组返回值清理、6 组数组解构、6 组临时实参、5 组形参默认值、59 组多分支返回和 22 组转交。

脚本逐组运行 200 组生命周期用例和 287 组 Lambda 用例，另有 18 组展开和剩余参数用例只与种子 VM 对照。生产版 Linux x86-64 ELF、自举字节码和自举 ELF 的输出都要与种子 VM 一致。

回归覆盖不同层数租约数组的两个分支，以及没有调用入口、只转交参数的私有互递归函数。生产版的适用条件见[按调用点推断函数类型](manual.md#按调用点推断函数类型)。

完整示例见[关闭](../examples/resources.jx)、[所有权转移](../examples/ownership.jx)和[取消后重试](../examples/handoff.jx)。

### 后台前缀和

[双任务示例](../examples/workers.jx)在同一槽位依次投递两个缓冲区。两次 `startScan` 各启动一个独立线程，对各自的输入做带溢出检查的 i32 前缀和。函数从 `parallel all` 返回时先等待两个线程。

[四路扫描](../examples/bench/workers.jx)每路处理 8,192 个整数，再按启动顺序读取全部 32,768 项。种子 VM、生产 ELF、自举 JXB1 和自举 ELF 均输出 `65484 232422`。

| 操作 | 自举端行为 |
| --- | --- |
| `startScan(q)` | 成功才取走投递，票据变为 `started`。嵌套组合计最多 16 个未等待的任务 |
| `startMap(q, f)` | 对每个输入调用通过检查的标量函数。成功启动后，槽位可立即复用 |
| `requestStop(w)` | 与计算结果竞争，只有成功请求停止的一方得到 `true`。仍需等待退出 |
| `joined(w)`、`join(w)` | 等待确认后缓存终态。别名共享该终态，算术失败时报告溢出或取余除数为零 |
| `joinFor(w, ms)` | 零毫秒只轮询。超时返回 `timeout`，保留结果和任务名额 |
| `resultBuffer(w)` | 等待成功后可提取一次。取消或溢出时不交付部分结果 |
| `parallel all` | 先执行块内清理，再等待未显式等待的子任务，按启动序号合并算术错误，随后执行外层清理 |
| `parallel` | 首个提交的算术错误触发组内快速失败。已提交的结果仍可提取 |
| `setDeadline(ms)` | 只接受更早的期限。内层组继承外层的绝对期限，缩短内层期限不改变外层 |
| `cancelGroup()` | 首次成功停止当前组时返回 `true`。停止后拒绝新任务，保留原投递 |

[JXB1 宿主](../compiler/host/scan.rs)把独立的整数数组交给 Rust 线程。首次限时等待会创建一个观察线程，后续轮询复用它。只有父线程接触 JX 句柄。

[原生适配代码](../compiler/host/scan64.S)复用[生产版线程实现](../src/machine/x64/worker.S)。父线程等待内核清除线程标识后再回收映射。两条路径都只在成功后写回结果。

原生工作区为各任务槽指定独立的低地址提示，避开主线程内存池的扩展区。系统仍负责选择空闲地址。回归用例同时启动两个各含 1,048,576 个整数的映射任务，并核验两个结果的最后一项。

### 后台映射与任务组

[双路变换](../examples/parallel.jx)分别对三个整数求绝对值和线性变换。[标定示例](../examples/kernels.jx)用局部常量、提前返回和助手函数处理输入。[限时示例](../examples/deadline.jx)演示零毫秒轮询与重试。

`startMap(q, f)` 的第二个参数须是顶层函数名，可以是导入别名。与种子 VM 一样，编译器先检查实参个数和标签，再在检查任何函数体之前拒绝不合格的入口，报告 `startMap requires a named, closed fn(i32): i32 with scalar constants, branches and closed calls only (at most 64 nodes and 8 call levels)`。入口和助手都须显式声明一个 `i32` 参数及 `i32` 返回值。助手在声明模块中解析，可使用该模块未导出的函数。

[编译检查](../compiler/kernels.jx)会展开助手，最多允许 64 个节点和 8 层调用。允许局部 `const`、整数算术、位运算、比较、条件选择、分支和提前返回。捕获全局值、递归、循环和有副作用的调用会被拒绝。

两种后端使用同一份[标量指令实现](../compiler/host/kernel.rs)。工作线程只读自己的指令副本，分支只能向前跳转。未选中的分支不求值，已执行的初始化式和实参即使结果未使用也会检查溢出。

| 基准 | VM、生产 ELF、自举 JXB1 与自举 ELF 的相同输出 |
| --- | --- |
| [四路映射](../examples/bench/parallel.jx) | `697384297 431427` |
| [两路标定](../examples/bench/kernels.jx) | `1022 5263 10637138 298729` |
| [共享期限](../examples/bench/deadline.jx) | `503656405 58349` |

父路径因错误退出任务组时，在第一条清理之前请求停止组内任务。这样即使 `errdefer` 调用 `join`，也不会启动尚未发布的任务。组内捕获并处理的异常不会触发整组停止。

### 计划任务与分区借用

[依赖示例](../examples/waits.jx)把多个任务编入同一批次并组合依赖规则。[审计示例](../examples/audit.jx)把映射结果交给前缀和任务。依赖规则仅接受同一个组内尚未发布的计划任务。

| 操作 | 自举端行为 |
| --- | --- |
| `planScan(q)`、`planMap(q, f)` | 登记成功即取走投递并释放槽位，发布批次后才执行 |
| `after(w, a)`、`afterBoth(w, a, b)`、`afterEither(w, a, b)` | 等待指定任务、两者或任一。每个任务只能登记一条规则 |
| `runPlan()` | 发布当前批次。没有待发布的任务时返回 `false` |
| `join(w)`、`joinFor(w, ms)` | 等待未发布的任务会发布所在批次，包括零毫秒轮询。等待已取消的任务不会顺带发布其他任务 |
| `planReadScan(b)` | 持有整块缓冲区的读权限，等待确认后归还。多个读者可并存 |
| `planRangeScan(b, lo, hi)` | 扫描左闭右开区间，允许重叠读取，拒绝与写区间重叠 |
| `planWriteMap(b, lo, hi, f)` | 独占左闭右开区间，使用 `join` 等待。结果写回原缓冲区，不能用 `resultBuffer` 提取 |

有其他可运行分支时，`afterEither` 允许环形引用。若所有分支均被阻断，诊断会列出任务序号和依赖位置。位置最多保留 36 个 ASCII 字符，优先保留行列号和路径尾部，非 ASCII 字符显示为 `?`。

[共享读取](../examples/read_scan.jx)和[混合区间](../examples/mixed_ranges.jx)通过同一缓冲区的所有别名检查权限，嵌套组也遵守这些限制。等待超时不归还权限。

[分区写入](../examples/write_map.jx)成功后保留该区间，直到缓冲区最后一个分区任务确认结束，再合并成功的写入。失败或取消的区间保留原值。缓冲区已进入关闭流程时丢弃待写回的数据。

自举实现把借用区间复制为独立快照，工作线程只接触自己的整数数组。与生产版相比会多占用内存，尚未实现零拷贝读取和工作区复用。

| 基准 | VM、生产 ELF、自举 JXB1 与自举 ELF 的相同输出 |
| --- | --- |
| [审计](../examples/bench/audit.jx) | `725617 749773` |
| [依赖调度](../examples/bench/waits.jx) | `90205192 218561` |

### 现有示例的原生覆盖

完成[完整自举](#同时复验原生字节码及诊断)后，用同一组示例对照生产编译器与自举端。脚本逐个检查源码并验证生成和链接，列出差异及第一条错误，不执行示例产物。

```sh
python3 -B tools/selfhost_examples.py --seed "$seed" \
    --jxc "$work/boot/native3" --jxb "$work/boot/jxb"
```

本轮 `examples/` 顶层的 89 个 JX 文件都通过 `jx check`。生产编译器能构建其中 83 个。自举字节码和原生 ELF 两条路径覆盖相同的 83 个示例。

其余 6 个示例在生产版 `jx build` 下遇到的首个错误如下。一个示例可能依赖多项尚未支持的功能。

| 示例 | 原生构建的首个阻碍 |
| --- | --- |
| [async_bytes.jx](../examples/async_bytes.jx) | 严格 AOT 无法识别异步读取函数 `awaitStdinByte` |
| [coroutines.jx](../examples/coroutines.jx)、[isolated.jx](../examples/isolated.jx) | 严格 AOT 无法识别协程让出函数 `yieldNow` |
| [industrial.jx](../examples/industrial.jx)、[registers.jx](../examples/registers.jx) | `std.device` 需要 VM |
| [network.jx](../examples/network.jx) | `std.net` 需要 VM |

对新增的 `audit`、`waits`、`mixed_ranges`、`read_scan`、`runtime`、`write_map` 另做运行核验。每个示例在 VM、生产 ELF、三代自举字节码和三代自举 ELF 上的输出一致。

此前另用第 2 代原生编译器尝试了 `examples/` 顶层的 68 个 JX 文件。21 个成功生成 Linux ELF，清空环境变量运行后输出均与种子一致。其余 47 个未生成原生程序。

`file_lines.jx` 与 `source_stats.jx` 另对照了写入文件的内容。

其中 `hello.jx` 已能拼接并打印中文。`lexer.jx` 可使用默认参数和类，`ordering.jx` 可按 `compareTo` 比较实例。`virt.jx` 在此仅比较顶层代码，未启动固件或调用板级入口。

### 编译容量

拆分字符串和逐字符迭代时，原生程序复用 128 个只读 ASCII 字符串，数组元素仍可单独改写。生成原生代码时，无转义序列的字面量直接使用原文。

[ELF 写入器](../compiler/elf.jx)每八个 UTF-8 字节合并为一段十六进制文本，余数逐字节处理。这样既能减少长字符串占用的临时数组槽，又能按原始字节数计算地址。

写入镜像前，[字符串拼接函数](../compiler/lexer.jx)通常每批最多合并 32 个片段。当输入达到 32,768 个片段时，每批最多合并 96 个。后续轮次复用空余槽位补齐末批，减少中间副本。

[拼接回归](../tools/selfhost.py)核对 32 种输入长度，覆盖分批阈值两侧、空串、中文和表情。逐字节比较输出，检查末批是否丢失、重复或错序。

检查闭包接口、泛型、借用语法和并行块时，编译器按下标扫描语法树，避免在原生内存池中保留整张节点表的迭代副本。

词法扫描复用标识符的临时数组。生成机器码时，常用操作码直接比较，避免为每条指令反复拼接带空格的字符串。重定位时按下标读取只读的修补记录，省去整张表的临时副本。

解析表达式时直接比较运算符，遇到表达式末尾时不再为每一级优先级拼接临时字符串。读取局部变量时也先直接判断绑定类型。

编译器自身有 91,296 行函数头和指令。在 144 MiB 进程地址空间限制下重编自身三次，生成的原生镜像均与第 3 代相同。

三次峰值常驻内存的中位数为 121,148 KiB，由 `/usr/bin/time -f %M` 记录。

[容量回归](../tools/selfhost.py)用 48,000 次加法生成 192,013 行函数头和指令。旧版用尽 256 MiB 内存池。新版原生和字节码编译器生成相同的 4,753,734 字节 ELF，运行结果与 JXB1 一致。

| 进程地址空间限制 | 验证结果 |
| --- | --- |
| 8 MiB | 小文件按 16 MiB 上限读取成功，跨 64 KiB 边界的汉字完整。重编自身时报告内存不足，未创建输出。大数组和字符串在同一限制下也能稳定报错，解除限制后均可运行 |
| 16 MiB | 数组扩至 1,048,576 项，再生成 160,000 次包含数组的模板字符串。别名、扩容前的数据和模板结果均与种子 VM 一致 |
| 64 MiB | 读入、解析、编码并写回 2,240,045 字节 JSON，逐字节一致。通过别名更新 300,000 次后，原实例和数组中的引用均读到正确的 64 位整数 |

另用重复机器码块和一个中文字符串单独测试文件上限。16 MiB 的 JXE1 可以链接并运行。机器码或常量池多 1 字节时生成器报错，链接器也拒绝超限文件。各项失败均未创建目标文件。

回归入口为 `cargo test --locked --offline --test cli -- frontend::`。自动化用例独立构建运行时，在临时目录内执行，并在结束后清理。
