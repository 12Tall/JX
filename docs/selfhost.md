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
| 数组操作 | [array64.jx](../compiler/array64.jx) 生成数组分配、索引检查、扩容和嵌套打印代码 |
| 字符串操作 | [text64.jx](../compiler/text64.jx) 生成按字符访问、按内容判等、查找、拼接、拆分、替换和转换代码 |
| 对象与类 | [objects64.jx](../compiler/objects64.jx) 按插入顺序保存动态字段，按声明布局访问类与结构体字段，检查键是否存在 |
| JSON 解析 | [reader.rs](../compiler/host/reader.rs) 将已校验的值写入原生内存，复用[语法解析器](../src/value/json_syntax.rs)和[临时树](../src/machine/x64/reader_common.rs) |
| 字符分类 | [unicode64.jx](../compiler/unicode64.jx) 按标量解码 UTF-8，二分查找字符属性，生成转义文本 |
| 文件与参数 | [files64.jx](../compiler/files64.jx) 处理参数、退出码和配对结果。文件服务复用生产后端的 Linux 系统调用 |
| 生成文件 | [elf.jx](../compiler/elf.jx) 写 ELF 头、常量池，回填相对地址，用十六进制文本 JXE1 传递完整镜像 |
| 发布 | `jxb link` 检查编码及基本 ELF 布局，解码并原子创建可执行文件。验收脚本确认最终文件与 JX 生成的字节完全相同 |

支持 `i32`、`i64`、`f64`、布尔值、`null`、UTF-8 字符串、定长与动态数组、结构体、动态对象、基础类、带默认参数的函数和模块全局变量。整数支持加减乘、取余、位运算和比较。内置除法返回浮点数。

支持普通递归。当前调用帧没有待执行的清理动作或异常处理器，且返回约束兼容时，尾调用复用调用帧。参数数量不同或函数与实例方法交替调用时，原生后端会移动实参并保留原调用者的返回地址。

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

前三个字符分类接口要求非空且每个标量都匹配。`quoteChar` 只接受一个标量。字符表固定为 Unicode 17.0.0，共 2,417 段。运行时无需读取外部数据文件。

[适配代码](../compiler/host/services64.S)复用 [read_text.S](../src/machine/x64/read_text.S) 的 UTF-8 校验、限长读取、短写重试和排他发布。原生程序直接调用 Linux。读写出错时，数据槽为 `null`，错误槽为错误类别。

[写回服务](../compiler/host/replace64.S)只在程序调用替换函数时加入镜像。它通过 `/proc/self/fd` 重新打开已固定的普通文件，并在同一目录内暂存新内容。

提交前逐块核对旧内容，检查路径、文件标识、权限和时间戳，再原子重命名。最后一次核对和重命名之间仍有竞争窗口，请避免并发写同一文件。详见[写回限制](file-tools.md#开发版核对原文后替换文件)。

[生成器](../tools/selfhost_tables.rs)离线生成 [tables.jx](../compiler/tables.jx) 的字符表、文件服务、引用环检查、浮点转换和 JSON 读写代码。浮点转换和 JSON 解析共用一个原生模块，使用其中任一功能时嵌入。

生成器还会把[标准集合模板](../src/stdlib/collections)嵌入表中，编译用户程序时无需访问模板目录。

更新集合模板、工具链、共享语法、原生解析器或汇编后，在仓库根目录重新生成并比较。此操作使用 Linux x86-64 的 Rust 和 rust-lld。使用已有表的自举过程无需调用它们。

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

闭包使用当前模块中仅有一个 `call` 方法的接口。可以写 `fn Step(n) => n+1`，也可以用 `fn Step from twice` 包装同文件里签名匹配的函数。

同一次调用创建的闭包共享被捕获的可变局部变量和参数。再次调用工厂函数会得到独立状态。捕获 `const` 不允许重新赋值。更新共享变量仍会检查类型和引用环。

局部回调可以使用位置或具名实参。通过字段、数组元素或导入的回调调用时，请写 `obj.handler.call(3)`。打印只显示接口名，`JSON.stringify` 拒绝编码闭包。

当前不支持嵌套闭包、在类体或参数默认值中声明闭包、捕获解构绑定。闭包参数须为普通必选参数。原生后端从进程内存池分配对象，频繁创建闭包会持续占用内存。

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

### 单层解构和具名实参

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

暂不支持嵌套模式、剩余项或模式内部的默认值。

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
import { split, replaceAll } from "std.string"
const s = "甲🙂A"
print(s.length, utf8Length(s), s[1], s.indexOf("A"), utf8ByteAt(s, 0))
print(split(s, "🙂"), replaceAll(s, "🙂", "/"))
JX
env -i "$work/boot/native2" "$work/text.jx" "$work/text.jxe" --native
"$work/boot/jxb" link "$work/text.jxe" "$work/text"
env -i "$work/text"
```

字符串记录标量数、字节数和 UTF-8 内容。`.length`、索引、`slice(start,end)`、`indexOf` 和遍历均以 Unicode 标量计数。切片不含结束位置。组合字符可能占多个标量。

支持两个字符串相加、内容判等、模板插值、`String`、`std.string` 的 `split` 和 `replaceAll`，以及 `std.ascii` 的全部五个函数。字符串排序不在语言支持范围内。

`isAscii` 检查整串。`codeAt`、`toUpper` 和 `toLower` 拒绝包含非 ASCII 字符的输入。`fromCode` 接受 0 到 127，包含空字符。

空分隔符把字符串分成单个标量。空查找串的替换会插入到每个标量之间及首尾。非空查找串只匹配互不重叠的片段。字符串查找和切片需要扫描 UTF-8 数据，反复按位置取字符可能比一次遍历慢。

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

运行时不会搬动整块映射，以保持已有对象地址有效。映射末端受 2 GiB 地址边界约束。若后方无连续空间、系统拒绝申请或映射将越界，程序报告 `native arena exhausted` 并退出。

数组描述符占 24 字节，保存长度、容量、数据指针、元素检查函数和长度约束，每个元素占 8 字节。空数组首次追加时分配 4 个槽，后续按容量翻倍。缓冲区在内存池末端时原地扩容，否则搬移元素，所有别名仍指向同一个描述符。

模板先求值所有插值表达式，再分配临时数组。生成最终字符串后，将结果移到临时数组的起点，回收本次转换的临时空间。普通字符串和已搬移的旧缓冲区仍会占用空间直到进程退出。

索引越界、空数组弹出、分配失败或打印嵌套超过 64 层会报错退出。标量程序无需为数组保留内存。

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
| [link.jx](../compiler/link.jx) | 解析相对路径和导入别名，检查可见性、循环依赖、参数个数、继承布局和重写签名 |
| [emit.jx](../compiler/emit.jx) | 分配局部槽位，解析字段和方法，生成控制流、类型检查、复合赋值与返回指令 |
| [machine.rs](../compiler/host/machine.rs) | 核验函数、分支和栈深度。用显式栈调用函数，复用返回约束兼容的尾调用帧 |
| [services.rs](../compiler/host/services.rs) | 提供所需的文件、命令行、标准流、字符串及 Unicode 操作 |

每个模块上限 1 MiB，全图最多 64 个模块、4 MiB 源码。字节码产物最多 16 MiB，字节码调用栈最多保存 4096 个上层帧。相对路径按词法归一，建议使用无符号链接的源码树。

字节码支持函数、类、默认参数、数组、模板、条件、`while`、`do…while`、三段式 `for`、范围与集合迭代、`switch` 和分支贯穿。结构体和嵌套数组使用与原生路径相同的类型标注。

此路径没有生产版完整的类型、借用和资源检查。并发和完整标准库仍待移植。只处理可信代码和镜像，字节码检查不提供沙箱隔离。

## 实测

本机使用 Rust 1.93.0 生成基础表并构建静态 musl 字节码运行时。三代原生编译器 ELF 均为 968,719 字节。三代 JXB1 均为 524,564 字节，封装后各为 1,274,844 字节。

原生编译器 ELF 的 SHA-256 为 `42b3d33f736680b12a9818b833d74fb0cf2538b2ab255a7ff4584ed2ddeb09ca`。

| 核验 | 结果 |
| --- | --- |
| 构建与运行 | 原生和字节码编译器各取第 1、2 代，构建 58 组字节码和 58 组原生程序。两代对应产物相同，输出与种子 VM 一致，覆盖百万次互尾调用、嵌套数组、UTF-8 字符串、类、对象解构、键存在性、默认参数和空值 |
| 工具链 | 原生前端对 23 份编译器源码和 5 组诊断的输出与种子一致。字节码格式化工具的预览与种子一致 |
| 原生格式化 | 三代原生编译器和第 2 代字节码编译器生成同一份 208,556 字节的格式化 ELF。验证写回、重复运行、短写、原文变化、权限和链接保护 |
| Unicode | 用 Rust 1.93.0 的标准库作对照，全部 1,112,064 个标量的三种字符分类和单字符转义输出逐字节一致 |
| 64 位整数 | 三代原生编译器生成相同的 13,755 字节程序 `wide`。对照种子 VM 验证整数边界、类型转换、移位、别名写入和 JSON 编码 |
| 浮点数 | 三代原生编译器生成同一份 59,588 字节的 `floating` 和 55,590 字节的 `mean`。验证舍入、负零、极值、非有限数、索引和命令行参数 |
| JSON 编码 | 三代编译器生成相同的 [9,933 字节 ELF](../examples/json_encode.jx)。删除源码后用新参数运行，输出与种子一致并通过 Python 解析 |
| JSON 解析 | 三代编译器生成相同的 [53,794 字节 ELF](../examples/json_read.jx)。删除源码后用新文件复验 Unicode、数字边界、64 层嵌套和错误诊断 |
| 结构体与数组 | 三代生成同一份 59,744 字节的 `records`。验证导入别名、求值顺序、递归布局和定长数组 |
| 解构和调用 | 三代生成同一份 19,076 字节的 `patterns`。验证具名实参求值、参数默认值、解构失败时的输出和两万次尾调用 |
| 动态方法 | 三代生成相同的 61,958 字节程序 `named-methods`。验证跨模块同名类、接收者求值、默认值、十万次尾调用及 10 组调用错误与副作用 |
| 类与作用域 | 三代生成相同的 63,311 字节程序 `class-literals`。验证导入别名、字段顺序、作用域、默认值和 9 组初始化失败 |
| 单继承 | 三代生成相同的 20,355 字节程序 `inherit`。验证跨模块默认值、重写、`super`、父类数组、具名转发和十万次尾调用 |
| 接口 | 三代生成相同的 13,737 字节程序 `contracts`。验证私有类型、继承转发、多接口调用、遍历中替换和缩短数组、十万次不同参数数量的尾调用 |
| 函数值与闭包 | 三代生成相同的 17,945 字节程序 `callbacks`。验证共享变量、作用域遮蔽、默认值、跨模块调用、尾调用和循环中的状态隔离 |
| 泛型类 | 三代生成相同的 53,602 字节程序 `generics`。验证五种标量、具名实参、参数与类型同名、捕获泛型实例 |
| 标准集合 | 三代生成相同的 146,555 字节程序 `containers`。验证跨模块别名、哈希扩容、删除压缩、含零字节的 UTF-8 键和数组快照 |
| 平台服务 | 三代原生和字节码编译器生成相同的 15,824 字节 `platform`。核验路径、目录、环境、进程编号、子进程参数上限和退出码 |
| 双变量错误处理 | 三代生成相同的 12,229 字节程序 `paired`。验证文件存在和缺失时的分支、循环、提前返回及闭包捕获局部副本 |
| 自动组合 | 三代生成相同的 62,183 字节程序 `compose`。验证私有组件、构造顺序、跨模块默认值、接收者身份、具名实参和十万次尾调用 |
| 引用环 | 三代生成相同的 50,899 字节程序 `graphs`。验证共享节点和弹出后的写入。原生程序在 8 MiB 限制下对 9 万个节点连续检查 12 次，数据保持完整 |
| 块级清理 | 三代生成相同的 10,888 字节程序 `cleanups`。验证实参求值、跨模块默认值、循环和分支退出、递归返回。另测 7 组错误、延迟设置退出码和标准输出写入失败 |
| 异常处理 | 三代生成相同的 59,327 字节程序 `exceptions`。按预期输出核验两种后端的捕获、重新抛出、清理首错和循环退出。另测未捕获异常只报告一次 |
| 诊断 | 196 组公共编译错误、58 组种子与两种后端均拒绝的类型、解构及引用环错误、6 组字节码运行错误，另测 6 组原生拒绝和 83 组原生运行错误 |
| 发布 | 拒绝坏跳转、栈下溢、汇合深度冲突、未知函数、损坏的 JXE1 和异常 ELF 布局，保留已有文件 |
| 改动验证 | 临时修改 JX 生成器，重建后两种路径的示例均多输出 `rebuilt` |

### 现有示例的原生覆盖

此前另用第 2 代原生编译器尝试了 `examples/` 顶层的 68 个 JX 文件。21 个成功生成 Linux ELF，清空环境变量运行后输出均与种子一致。其余 47 个未生成原生程序。

`file_lines.jx` 与 `source_stats.jx` 另对照了写入文件的内容。

其中 `hello.jx` 已能拼接并打印中文。`lexer.jx` 可使用默认参数和类，`ordering.jx` 可按 `compareTo` 比较实例。`virt.jx` 在此仅比较顶层代码，未启动固件或调用板级入口。

### 编译容量

编译器自身有 44,047 行函数头和指令。在 96 MiB 进程地址空间限制下重编自身三次，生成的原生镜像均与第 3 代相同。`/usr/bin/time -f %M` 报告的峰值常驻内存中位数为 87,876 KiB。

[容量回归](../tools/selfhost.py)用 48,000 次加法生成 192,013 行函数头和指令。旧版用尽 256 MiB 内存池。新版原生和字节码编译器生成相同的 3,841,469 字节 ELF，运行结果与 JXB1 一致。

| 进程地址空间限制 | 验证结果 |
| --- | --- |
| 8 MiB | 重编自身时报告内存不足，未创建输出。大数组和字符串在同一限制下也能稳定报错，解除限制后均可运行 |
| 16 MiB | 数组扩至 1,048,576 项，再生成 160,000 次包含数组的模板字符串。别名、扩容前的数据和模板结果均与种子 VM 一致 |
| 64 MiB | 读入、解析、编码并写回 2,240,045 字节 JSON，逐字节一致。通过别名更新 300,000 次后，原实例和数组中的引用均读到正确的 64 位整数 |

另用重复机器码块和一个中文字符串单独测试文件上限。16 MiB 的 JXE1 可以链接并运行。机器码或常量池多 1 字节时生成器报错，链接器也拒绝超限文件。各项失败均未创建目标文件。

回归入口为 `cargo test --locked --offline --test cli -- frontend::`。自动化用例独立构建运行时，在临时目录内执行，并在结束后清理。
