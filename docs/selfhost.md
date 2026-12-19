# 用 JX 编译下一代编译器

实验编译器 `jxc` 可以用自己的源码构建下一代 Linux x86-64 原生编译器。它也能生成 JXB1 字节码。两条路径都已连续三代逐字节复验。

原生编译器能重建解析工具。格式化工具仍用字节码运行，原生路径尚未支持 `replaceTextIfUnchanged`。

默认 `jx build` 仍使用生产后端。下面的 `--native` 仅供实验编译器使用。

## 只复验原生编译器

在 Linux x86-64 仓库根目录操作。使用本仓库开发版的 `jx` 和 Python 3.11+。如果已有编译好的种子，可以直接设置 `seed` 为它的绝对路径。

```sh
seed=$(command -v jx)
work=$(mktemp -d)
python3 -B tools/selfhost.py --native-only --seed "$seed" --out "$work/native"
cmp "$work/native/native1" "$work/native/native2"
cmp "$work/native/native2" "$work/native/native3"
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

本机得到 1,434 字节的 ELF，输出 `JX 42`。它只有一个只读可执行的加载段和不可执行栈声明。程序通过 Linux 系统调用输出和退出，运行时无需字节码解释器、动态链接器或 `/proc`。

| 步骤 | 由谁完成 |
| --- | --- |
| 解析、名称绑定与控制流 | 两种输出共用同一个 JX 前端，先在内存中生成指令 |
| 生成机器码 | [x64.jx](../compiler/x64.jx) 分配栈帧和全局槽，生成运算、分支、调用和检查 |
| 输出与错误处理 | [print64.jx](../compiler/print64.jx) 生成整数格式化、短写重试和错误退出代码 |
| 数组操作 | [array64.jx](../compiler/array64.jx) 生成数组分配、索引检查、扩容、快照和嵌套打印代码 |
| 字符串操作 | [text64.jx](../compiler/text64.jx) 生成按字符访问、按内容判等、查找、拼接、拆分、替换和转换代码 |
| 类与字段 | [objects64.jx](../compiler/objects64.jx) 分配实例，检查接收者类型，定位字段并按声明顺序格式化 |
| 字符分类 | [unicode64.jx](../compiler/unicode64.jx) 按标量解码 UTF-8，二分查找字符属性，生成转义文本 |
| 文件与参数 | [files64.jx](../compiler/files64.jx) 处理参数、退出码和配对结果。文件服务复用生产后端的 Linux 系统调用 |
| 生成文件 | [elf.jx](../compiler/elf.jx) 写 ELF 头、常量池，回填相对地址，用十六进制文本 JXE1 传递完整镜像 |
| 发布 | `jxb link` 检查编码及基本 ELF 布局，解码并原子创建可执行文件。验收脚本确认最终文件与 JX 生成的字节完全相同 |

支持 `i32`、布尔值、`null`、UTF-8 字符串、数组、基础类、带默认参数的函数和模块全局变量。整数支持加减乘、取余、位运算和比较。除法返回浮点数，暂不支持。

支持普通递归。尾调用在传入槽数相同（含方法接收者和省略的参数）且返回约束兼容时复用调用帧。动态类型错误、整数溢出、非法移位和取余除零会向标准错误写入诊断并退出。

原生路径最多接收 32,768 行指令和函数头。每个函数最多 64 个参数和 256 个局部槽，镜像最多 1 MiB，调用入口检查约 2 MiB 栈预算。需要系统有足够的栈空间。

指定 `--native` 后，遇到未支持的指令会报错并停止发布。JXE1 含可执行机器码，布局检查无法验证程序行为，只能使用可信输入。

### 文件服务与 Unicode

| 模块 | 原生子集 |
| --- | --- |
| `std.process` | `argCount`、`arg`、`setExitCode` |
| `std.fs` | `readText`、`writeTextNew`。创建时保留已有文件，不支持原地替换 |
| `std.io` | `readStdin`、`writeStdout`、`writeStderr` |
| `std.unicode` | `isAlphabetic`、`isAlphanumeric`、`isWhitespace`、`quoteChar`、`utf8Length`、`utf8ByteAt` |

前三个字符分类接口要求非空且每个标量都匹配。`quoteChar` 只接受一个标量。字符表固定为 Unicode 17.0.0，共 2,417 段。运行时无需读取外部数据文件。

[适配代码](../compiler/host/services64.S)复用 [read_text.S](../src/machine/x64/read_text.S) 的 UTF-8 校验、限长读取、短写重试和排他发布。原生程序直接调用 Linux。读写出错时，数据槽为 `null`，错误槽为错误类别。

[生成器](../tools/selfhost_tables.rs)离线生成 [tables.jx](../compiler/tables.jx) 的字符表和文件服务机器码。普通构建只用已保存的 JX 文件。更新 Rust、Unicode 或共享汇编后，用对应版本工具链核对差异。

```sh
rustc --edition 2024 -Dwarnings -O tools/selfhost_tables.rs -o "$work/tables"
"$work/tables" > "$work/tables.jx"
cmp compiler/tables.jx "$work/tables.jx"
```

### 默认参数和类

省略尾部参数才会触发默认值。显式传入 `null` 会保留该值，带类型标注的参数仍需通过类型检查。函数自然结束和空返回都会得到 `null`。

```jx
class Counter(value: i32 = 1) {
    add(step: i32 = 2) { value += step }
}
fn pick(x = 7) => x
const c = Counter()
print(c.add(), c.value, pick(), pick(null)) // null 3 7 null
```

类使用构造参数声明字段。支持别名、字段更新、方法调用、算术运算符和 `compareTo`。实例相等按身份判断。未初始化或未声明的类字段会报错。动态对象和 JSON 仍请使用生产版 VM。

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

支持两个字符串相加、内容判等、模板插值、`String`、`std.string` 的 `split` 和 `replaceAll`，以及 `std.ascii` 的 `isAscii` 和 `codeAt`。字符串排序不在语言支持范围内。

空分隔符把字符串分成单个标量。空查找串的替换会插入到每个标量之间及首尾。非空查找串只匹配互不重叠的片段。字符串查找和切片需要扫描 UTF-8 数据，反复按位置取字符可能比一次遍历慢。

### 原生数组

下面的例子会输出 `[11, 21, 10, 20] 4`。遍历开始时复制元素，循环内的追加不会扩大本次迭代范围。原数组扩容后，别名仍指向同一数组。

```jx
const xs: i32[] = [10, 20]
const alias = xs
for value, index in xs {
    xs[index]++
    xs.push(value)
}
print(alias, xs.length)
```

支持动态数组字面量、长度、索引读写、复合赋值、`push`、`pop`、引用判等和嵌套打印。数组形参只检查外层类型。快照是浅拷贝，嵌套数组仍共享引用。

类实例、数组和动态字符串共用可读写、不可执行的低地址内存。普通程序用 `mmap` 预留 16 MiB。调用文件服务的程序预留 256 MiB，以容纳语法树和输出缓冲区。物理内存按需使用。

数组描述符占 16 字节，每个元素占 8 字节。动态字符串、旧缓冲区及快照在进程结束时一起释放，长时间运行的程序可能耗尽空间。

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
| [link.jx](../compiler/link.jx) | 解析相对路径和导入别名，检查可见性、循环依赖和参数个数，依赖先初始化 |
| [emit.jx](../compiler/emit.jx) | 分配局部槽位，解析字段和方法，生成控制流、类型检查、复合赋值与返回指令 |
| [machine.rs](../compiler/host/machine.rs) | 核验函数、分支和栈深度。用显式栈调用函数，复用返回约束兼容的尾调用帧 |
| [services.rs](../compiler/host/services.rs) | 提供所需的文件、命令行、标准流、字符串及 Unicode 操作 |

每个模块上限 1 MiB，全图最多 64 个模块、4 MiB 源码。字节码产物最多 16 MiB，字节码调用栈最多保存 4096 个上层帧。相对路径按词法归一，建议使用无符号链接的源码树。

字节码支持函数、类、默认参数、数组、模板、条件、`while`、`do…while`、三段式 `for`、范围与集合迭代、`switch` 和分支贯穿。支持部分类型标注，数组只检查外层形状。

此路径没有生产版完整的类型、借用、成环和资源检查。闭包、泛型、继承、解构、并发和完整标准库仍待移植。只处理可信代码和镜像，字节码检查不提供沙箱隔离。

## 实测

本机使用 Rust 1.93.0 生成基础表并构建静态 musl 字节码运行时。三代原生编译器 ELF 均为 437,730 字节。三代 JXB1 均为 210,502 字节，封装后各为 866,574 字节。

原生 ELF 的 SHA-256 为 `d115b86a34f6ccacbc334a1d407a1ef24acb87d954add089575916aabf140806`。源码或工具链变化后可重新运行脚本验证当次的三代一致性。

| 核验 | 结果 |
| --- | --- |
| 构建与运行 | 原生和字节码编译器各取第 1、2 代，构建 20 组字节码和 20 组原生程序。两代对应产物相同，输出与种子 VM 一致，覆盖百万次互尾调用、嵌套数组、UTF-8 字符串、类、默认参数和空值 |
| 工具链 | 原生前端对 17 份编译器源码和 5 组诊断的输出与种子一致。字节码格式化工具的预览与种子一致 |
| Unicode | 用 Rust 1.93.0 的标准库作对照，全部 1,112,064 个标量的三种字符分类和单字符转义输出逐字节一致 |
| 诊断 | 14 组公共编译错误、4 组字节码运行错误，另测 7 组原生拒绝和 33 组原生运行错误 |
| 发布 | 拒绝坏跳转、栈下溢、汇合深度冲突、未知函数、损坏的 JXE1 和异常 ELF 布局，保留已有文件 |
| 改动验证 | 临时修改 JX 生成器，重建后两种路径的示例均多输出 `rebuilt` |

### 现有示例的原生覆盖

本轮另用第 2 代原生编译器尝试了 `examples/` 顶层的 68 个 JX 文件。21 个成功生成 Linux ELF，清空环境变量运行后输出均与种子一致。其余 47 个未生成原生程序。

`file_lines.jx` 与 `source_stats.jx` 另对照了写入文件的内容。

其中 `hello.jx` 已能拼接并打印中文。`lexer.jx` 可使用默认参数和类，`ordering.jx` 可按 `compareTo` 比较实例。`virt.jx` 在此仅比较顶层代码，未启动固件或调用板级入口。

容量回归覆盖 8,412 行函数头和指令。编译器自身有 20,584 行。分支回填按名称建立索引，避免为每个跳转重复复制全部标签。

回归入口为 `cargo test --locked --offline --test cli -- frontend::`。自动化用例独立构建运行时，在临时目录内执行，并在结束后清理。
