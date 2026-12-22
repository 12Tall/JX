# 同步文件工具接口

[标准库路线图](stdlib-plan.md)中的 C1 覆盖整套文件工具。[版本计划](v0.3.0-plan.md)把接口设计、文本与字节操作、文件工具实现分别列为 03-C1、03-C2、03-C3。

**v0.3.0 已实现下表全部接口。** 03-C3 在 Linux x86-64 上对照 VM、默认后端生成的独立 ELF 和 Rust 后端。[完整示例](../examples/file_lines.jx)用两个参数指定输入与报告文件。

## 入口与结果

沿用具名导入。表中的“配对”表示用 `const value, err = …` 接收。成功时 `err == null`，失败时 `err` 是区分大小写的类别字符串。

| 模块 | 调用与参数类型 | 成功结果 |
| --- | --- | --- |
| `std.fs` | `readText(path: string, limit: i32)` | 配对，`string` 全文 |
| | `writeTextNew(path: string, text: string)` | 配对，`i32` 写入字节数 |
| `std.path` | `joinPath(base: string, part: string)` | 配对，`string` 拼接结果 |
| `std.io` | `readStdin(limit: i32)` | 配对，`string` 从当前位置到 EOF 的文本 |
| | `writeStdout(text: string)` | 配对，`i32` 写入标准输出的字节数 |
| | `writeStderr(text: string)` | 配对，`i32` 写入标准错误的字节数 |
| `std.process` | `argCount()` | `i32` 用户参数个数 |
| | `arg(index: i32)` | 配对，`string` 第 `index` 个参数，从 0 开始 |
| | `setExitCode(code: i32)` | 无返回值，仅作语句 |

配对结果沿用[读取检查规则](manual.md#stdfs-限长文本读取)。静态检查和构建要求先证明同一次调用成功才能使用值，写入计数也如此。只关心错误时用 `const _, err = …`。

普通 VM 实际使用未经检查的值时，成功则警告，失败则报运行时错误。JSON 诊断模式省略文本警告。

返回错误类别不会触发 `errdefer`。调用方决定诊断和退出状态。接口内部负责缓冲和清理，调用方拿不到文件句柄。检查和编译期间不执行用户 I/O。

## 路径

路径是 1 到 4095 个 UTF-8 字节，含 NUL、空串或过长返回 `InvalidPath`。相对路径从运行时进程工作目录解析。分隔符为 `/`，反斜杠和空格是普通字符。

`joinPath` 校验两个输入及结果，拒绝以 `/` 开头的第二项。将第一项末尾的连续斜杠替换为一个斜杠，缺少时补一个。保留其余字符，既不访问磁盘也不展开环境变量。

| 输入 | 结果 |
| --- | --- |
| `"/"`、`"甲.jx"` | `"/甲.jx"` |
| `"src//"`、`"./a//b/"` | `"src/./a//b/"` |
| `"a/link"`、`"../b"` | `"a/link/../b"` |
| `"src"`、`"/tmp/a"` 或 `""` | `InvalidPath` |
| 4093 个 ASCII 字符、`"甲"` | 拼接后 4097 字节，`InvalidPath` |

读文件跟随符号链接。写入允许父目录中的链接，拒绝占用目标名的任何链接。保留 `..`，拼接结果可能指向基目录之外。文件系统对单个分量的限制在访问时才生效。

## 读取

`limit` 含两端，单位为字节。缓冲读取遇短读继续，遇中断重试，遇 EOF 结束。最多取 `limit + 1` 字节。保留 BOM、NUL、CR 和 LF。空输入成功，超限或编码失败时不交付前缀。

| 检查顺序 | 错误类别 | 条件 |
| --- | --- | --- |
| 1 | `InvalidLimit` | 小于 0 或大于 16,777,216 |
| 2 | `InvalidPath` | 文件路径未通过上述校验 |
| 3 | `NotFound` / `PermissionDenied` | 文件或父目录缺失、中间分量非目录 / 打开被拒 |
| 4 | `IoError` | 其他打开错误、文件信息查询失败、非普通文件、读取或关闭失败 |
| 5 | `TooLarge` | 已读字节超过上限，优先于编码错误 |
| 6 | `InvalidUtf8` | 上限内的数据含非法或不完整的 UTF-8 序列 |

标准输入跳过路径和普通文件检查，返回时保持打开。恰好达到上限也要等到 EOF 或多读一个字节。超限时该字节已消费，后续读取从剩余字节开始。非阻塞流暂不可用返回 `WouldBlock`，已消费的字节无法回退。

## 写入与清理

单次写入最多 16,777,216 个 UTF-8 字节。文件先校验路径，再检查大小。超限返回 `TooLarge`，尚未写入。原样写出文本，包括 NUL，不添加换行。`"甲\n"` 成功返回 4。

`writeTextNew` 要求最后一个分量是文件名。`/`、`out/`、末尾为 `.` 或 `..` 的路径返回 `InvalidPath`。创建、发布和清理使用同一份已解析的父目录引用。

| 阶段 | 约定 |
| --- | --- |
| 新建 | 不创建父目录。先排他创建同目录临时文件，权限为 `0600` 再受 umask 限制。空串也要发布空文件。 |
| 临时名 | 避开目标名。临时名被占用时换名，有限次尝试耗尽返回 `IoError`。仅发布时的目标名冲突返回 `AlreadyExists`。 |
| 写完 | 短写从未写部分继续，中断重试。非空请求写出零字节返回 `IoError`，避免空转。返回成功前完成缓冲写出。 |
| 关闭 | 每个自有描述符仅关闭一次，即使关闭被中断。读写先失败时保留首错。仅关闭失败返回 `IoError`。 |
| 发布 | 写完并关闭成功后，以禁止覆盖的原子重命名发布。目标名已占用返回 `AlreadyExists`，包括悬空链接。禁止先检查再覆盖。 |
| 清理 | 失败只清理本次拥有的临时名，保留首错。清理本身失败可能留下临时文件。禁止删除目标。成功不保证断电后持久化。 |

发布成功后再关闭父目录描述符。若这一步失败，返回 `IoError` 并保留已发布的文件。调用方应检查目标，避免盲目重试。

父目录解析失败和权限失败沿用读取类别。其余文件错误归入 `IoError`，包括平台无法完成无覆盖发布。两个进程争用同一新文件时至多一个成功，旧内容始终保留。

标准流由进程持有，库只借用。按调用顺序写同一流，与 `print` 混用时保持标准输出顺序。写入失效管道返回 `BrokenPipe`，避免进程被 SIGPIPE 提前终止。

跨后端对照以进程启动时三个标准描述符均已打开为前提。若启动前关掉描述符，Rust 启动代码可能接到 `/dev/null`，默认 ELF 会在访问时遇到 `IoError`。

需要处理管道错误时请用 `writeStdout` 或 `writeStderr`。已有的 `print` 没有配对返回值，向失效管道打印可能直接终止程序。

非阻塞输出暂不可用返回 `WouldBlock`，其他输出失败为 `IoError`。流可能已送出部分字节，失败后不能假定整段重发安全。不同流之间没有合并顺序保证。

## 开发版核对原文后替换文件

Linux x86-64 VM 提供 `std.fs.replaceTextIfUnchanged(path, original, text)`。三个参数都是字符串。用 `const n, err = …` 接收结果。成功时 `n` 是新文本的 UTF-8 字节数。

路径无效或文本超限时返回 `InvalidPath` 或 `TooLarge`。原文和新文本各限 16 MiB。文件系统和元数据检查失败时，`err` 为具体错误消息。应检查 `err != null`，不要依赖消息的语言或拼写。

[替换实现](../src/formatter/save.rs)与 Rust 格式化器共用。目标须为只有一个硬链接的可写普通文件。拒绝符号链接、特殊权限位以及无法保留的所有者、属组、ACL 或扩展属性。

在同目录写入临时文件，提交前重新比对原文件内容、标识和元数据，再原子重命名。最后一次检查与重命名之间仍有竞争窗口，调用方应避免并发写同一文件。失败时清理本次创建的临时文件。

[JX 格式化工具](jx-formatter.md)会跳过无变化的写回。替换成功后若状态消息写入标准输出失败，文件已更新。

实验性[自举编译器](selfhost.md)生成的 Linux x86-64 ELF 也支持该替换函数，写回需要 `/proc/self/fd`。生产版 `jx build` 的原生后端仍不支持该函数。

## 程序参数与退出

普通文件运行时，驱动只消费第一个分隔符 `--` 及之前的选项。无分隔符时沿用现有命令行，用户参数为零。独立程序仅排除可执行文件名。下表展示相同的参数序列。

```sh
jx run main.jx --check-safety -- "甲 乙" "" --jit --
jx main.jx -- "甲 乙" "" --jit --
./app "甲 乙" "" --jit --
```

`argCount()` 返回 4。依次取得 `"甲 乙"`、`""`、`"--jit"`、`"--"`。不再拆词或解析选项。运行时保留原始参数，在调用 `arg` 时单独校验 UTF-8，非法参数仍占一个位置。

负下标或下标达到参数个数返回 `ArgOutOfRange`。非法编码返回 `InvalidUtf8`，不影响其他参数。VM 需在驱动解码前分离程序参数，ELF 从启动参数读取。

首批只为普通文件运行和独立程序传参。构建和检查不接收运行期参数。REPL、`-e`、JIT 和任务调度命令保留各自语法，不扩展传参。

`setExitCode` 接收 0 至 255，越界报运行时错误。默认值为 0，正常结束时采用最后一次设置。设置后继续执行和清理，非零值本身不触发 `errdefer`。未处理的运行时错误以 1 退出。

`--diagnostic=json` 只控制引擎诊断。程序主动写出的标准错误依然是原始字节。若其末尾缺少 LF，引擎在输出 JSON 诊断前先补一个 LF。读取方应允许诊断行之前存在程序输出。

## 现在可复验的读取样例

将下列代码保存为 `read.jx`。先在空目录中执行 `jx check read.jx` 和 `jx build read.jx -o reader`，再创建输入。对照 `jx run read.jx` 与 `./reader`。

```jx
import { readText } from "std.fs"
const data, err = readText("input.jx", 26)
if err == null {
    print(data.length)
} else {
    print(err)
}
```

各行独立运行。样例处理了错误，退出状态均为 0，标准错误为空。表内 `\n` 表示一个 LF 字节。

| `input.jx` 的内容 | 字节数 | 标准输出 |
| --- | --- | --- |
| `print("甲")\nprint("乙")\n` | 26 | `22\n` |
| 空文件 | 0 | `0\n` |
| 文件缺失 | — | `NotFound\n` |
| 单字节 `FF`（十六进制） | 1 | `InvalidUtf8\n` |
| 两行样例末尾再加一个 `FF` 字节 | 27 | `TooLarge\n` |

## 03-C3 验收用例

在仓库根目录运行。第一次用 VM 创建报告，第二次用独立 ELF 写入同一目标，预期报 `write AlreadyExists`，退出状态为 1。

```sh
work=$(mktemp -d)
printf 'print("甲")\nprint("乙")\n' > "$work/input.jx"
jx run examples/file_lines.jx -- "$work/input.jx" "$work/report"
jx build examples/file_lines.jx -o "$work/lines"
"$work/lines" "$work/input.jx" "$work/report"
cat "$work/report"
```

用两个参数指定输入和新结果文件。限制输入为 26 字节。以 LF 计行，未以 LF 结束的非空尾段另计一行。CRLF 计一次，末尾 LF 后不补空行。先发布结果，再原样写到标准输出。

下表的 `∅` 表示流中没有字节。除特别说明外，目标名起初空闲，失败时没有新结果文件。诊断末尾均带一个 LF。

| 输入与条件 | 结果文件 | 标准输出 | 标准错误 | 状态 |
| --- | --- | --- | --- | --- |
| 两行样例 | `lines=2\n` | `lines=2\n` | ∅ | 0 |
| 空文件 | `lines=0\n` | `lines=0\n` | ∅ | 0 |
| 同一目标再运行，输入换成空文件 | 保留原 `lines=2\n` | ∅ | `write AlreadyExists\n` | 1 |
| 输入缺失 | 无 | ∅ | `read NotFound\n` | 1 |
| 十六进制 `FF` | 无 | ∅ | `read InvalidUtf8\n` | 1 |
| 27 字节 | 无 | ∅ | `read TooLarge\n` | 1 |
| 非特权用户打开输入被拒 | 无 | ∅ | `read PermissionDenied\n` | 1 |
| 目标目录禁止新建 | 无 | ∅ | `write PermissionDenied\n` | 1 |
| 参数个数不为 2 | 无 | ∅ | `usage INPUT OUTPUT\n` | 2 |

另测 `readStdin(3)` 从已关闭写端的管道读取 `甲X乙`。先返回 `TooLarge`，再调用一次得到 `乙`，第三次得到空串。分别向两个标准流写 `甲\n`，各自返回 4，后续写入仍可用。

[CLI 测试](../tests/cli/file_tools.rs)逐字节对照三个后端，独立程序运行前移走源码并清空工具链路径。发布后标准输出失败仍保留结果文件。

在有 `strace` 和 Rust musl 目标库的 Linux x86-64 上，可运行[故障注入探针](../tools/file_tools_probe.py)。它在临时目录中验证短传输、中断、关闭、清理与已有目标保护。

```sh
cargo test --locked --offline --test cli -- file_tools::
python3 -B tools/file_tools_probe.py --jx target/debug/jx
```

## 03-E1 源码统计工具

[source_stats.jx](../examples/source_stats.jx)读取 UTF-8 文件，调用 [JX 词法扫描器](../examples/modules/lexer.jx)，再排他新建报告。

工具沿用 C3 的 **26 字节输入上限**，便于用两行源码验证边界。

在仓库根目录运行。VM 和独立 ELF 各用一个新文件名，便于比较结果。构建和执行独立程序时清空环境，避免依赖外部工具链。

```sh
work=$(mktemp -d)
printf 'print("甲")\nprint("乙")\n' > "$work/input.jx"
jx run examples/source_stats.jx -- "$work/input.jx" "$work/vm.txt"
env -i PATH=/nonexistent "$(command -v jx)" build examples/source_stats.jx -o "$work/stats"
env -i "$work/stats" "$work/input.jx" "$work/elf.txt"
cmp "$work/vm.txt" "$work/elf.txt"
```

成功时退出状态为 0，标准错误为空。报告和标准输出完全相同，每行以 LF 结束。

```text
lines=2
tokens=8
words=2
numbers=0
texts=2
symbols=4
```

`lines` 按 LF 计数，非空尾段另计一行。空文件的六项计数都为 0。`tokens` 是名称及关键字、数字、字符串和符号四类之和。空白、注释和 `End` 不计入总数。字符串内的内容不再拆分。

[词法对照表](lexer-bootstrap.md#03-e1-如何统计)列出样例的起止位置。扫描只覆盖[首轮子集](lexer-bootstrap.md#03-d2-对照范围)。工具不检查语法，也不执行输入中的代码。

| 输入或条件 | 标准错误（另加 LF） | 状态 | 输出文件 |
| --- | --- | --- | --- |
| 参数个数不为 2 | `usage INPUT OUTPUT` | 2 | 不变 |
| 文件缺失 | `read NotFound` | 1 | 不变 |
| 上限内含非法 UTF-8 | `read InvalidUtf8` | 1 | 不变 |
| 26 字节样例后再添一个字节 | `read TooLarge` | 1 | 不变 |
| 输入不可读 | `read PermissionDenied` | 1 | 不变 |
| `x = 1__0` | `lex 1:6 numeric separator must be between digits` | 1 | 不变 |
| 中文标识符 `分数` | `lex 1:1 outside lexer subset` | 1 | 不变 |
| 输出目录不可写 | `write PermissionDenied` | 1 | 不变 |
| 目标名已占用 | `write AlreadyExists` | 1 | 保留旧内容 |
| 发布后标准输出管道断开 | `stdout BrokenPipe` | 1 | 保留新报告 |

读取和扫描都成功后才尝试写入。若源码有词法错误且目标已存在，先报词法错误。报告发布后才写标准输出。写入和关闭失败时的清理规则见[写入与清理](#写入与清理)。

[验收测试](../tests/cli/source_stats.rs)先构建，再生成输入。执行 ELF 前移走工具及词法模块的源文件，清空环境。逐项对照 VM 和 ELF 的报告、标准输出、标准错误及退出状态。

```sh
cargo test --locked --offline --bin jx -- lexer::bootstrap_tests
cargo test --locked --offline --test cli -- bootstrap:: source_stats::
```

## 05-C1 目录、环境与子进程

[操作手册](manual.md#目录环境与子进程) · [目录计数示例](../examples/directory_count.jx) · [跨后端测试](../tests/cli/platform.rs)

### 可用平台

| 运行方式或构建目标 | 目录 | 环境读取 | 进程编号 | 同步启动子进程 |
| --- | --- | --- | --- | --- |
| Linux x86-64 VM | 支持 | 支持 | 支持 | 支持 |
| Linux x86-64 独立 ELF | 支持 | 支持 | 支持 | 支持 |
| Linux x86-64 Rust 参考产物 | 支持 | 支持 | 支持 | 支持 |
| Linux x86-64 [自举 ELF 和 JXB1](selfhost.md#linux-路径目录与进程) | 支持 | 支持 | 支持 | 支持 |
| Windows x64 交叉构建 | 拒绝 | 拒绝 | 支持 | 拒绝 |
| Linux AArch64 交叉构建 | 拒绝 | 拒绝 | 支持 | 拒绝 |
| AArch64 virt 裸机 | 拒绝 | 拒绝 | 拒绝 | 拒绝 |

构建时按实际调用检查能力。未执行的分支、模块初始化器和延迟清理中的调用也要检查。失败时指出源码位置以及缺失的服务，不生成产物。仅导入不触发检查。

缺失服务名依次为 `directory`、`environment`、`process` 和 `child process`。子进程还依赖进程服务。普通程序检查不会读取用户环境、创建目录或执行子进程。

### 目录和环境

除 `processId()` 外，下列调用都返回配对结果。沿用文件工具的路径长度、NUL 检查和成功分支规则。

| 模块与签名 | 成功值 | 边界 |
| --- | --- | --- |
| `std.fs.makeDir(path: string)` | 原路径 | 新建一层，权限为 0700 再受 umask 限制。同名文件、目录或链接均返回 `AlreadyExists`。 |
| `std.fs.removeDir(path: string)` | 原路径 | 仅删除空目录。非空返回 `NotEmpty`。不删除链接及其指向的目录。 |
| `std.fs.readDir(path: string, limit: i32)` | 以 NUL 分隔的名称串 | 只列直接子项，跳过 `.` 和 `..`，保留隐藏项。不递归，不排序。 |
| `std.os.currentDir()` | 运行时工作目录 | 绝对路径。超过 4095 字节返回 `TooLarge`。 |
| `std.os.getEnv(name: string)` | 指定变量的完整值 | 精确区分大小写。缺失返回 `NotFound`，已设置为空则成功返回空串。 |
| `std.os.processId()` | 直接返回 `i32` | VM 取本次运行的宿主编号，独立程序取自己的编号。 |

`readDir` 限制为 0 至 16 MiB，按名称和分隔符的 UTF-8 总字节数计算。末尾无分隔符。空目录返回空串。名称可含换行，拆分前先判断空串。

限制无效返回 `InvalidLimit`，超过限制返回 `TooLarge`，仅在长度合规后检查编码。名称含非法 UTF-8 时整次返回 `InvalidUtf8`。并发修改目录时不保证快照一致性。

环境变量名须为 1 至 4095 个 UTF-8 字节，禁止 NUL 和等号，违规返回 `InvalidName`。只解码指定变量的值。值或工作目录编码非法时返回 `InvalidUtf8`。接口只读。

### 启动并等待

`std.os.runProcess(path: string, args: string[])` 同步执行指定文件。路径必须含 `/`，例如 `./tool` 或 `/bin/echo`。不搜索 PATH，不经 shell 展开。参数中允许空串、空格和通配符。

| 条件 | 结果 |
| --- | --- |
| 程序路径不合规 | `InvalidPath` |
| 超过 128 项，或全部参数连同每项末尾一个 NUL 共超过 65,536 字节 | `TooLarge`。不计程序路径。 |
| 参数内嵌 NUL | `InvalidArgument` |
| 可执行文件缺失、没有执行权限 | `NotFound`、`PermissionDenied` |
| 正常退出 | 配对成功值为 0 至 255 的 `i32`，包括非零退出码。 |
| 被信号终止 | `Signaled` |
| 其他系统错误 | `IoError` |

子进程的第一个参数为程序路径，后面跟随逐项传入的参数。子进程使用空环境，继承工作目录与标准流。等待没有超时，调用方应选择能自行结束的程序。

独立 ELF 用带 `O_CLOEXEC` 的管道传递启动错误。执行成功时内核自动关闭管道写端。父进程等待指定子进程，遇中断重试。这样可以区分执行文件失败和程序自行退出 127。VM 与 Rust 参考产物使用 posix_spawn 和 waitpid。

### 本地复验

```sh
cargo test --locked --offline --bin jx -- machine::target::
cargo test --locked --offline --test cli -- platform::
work=$(mktemp -d)
mkdir "$work/input"
touch "$work/input/甲" "$work/input/.hidden"
jx build examples/directory_count.jx -o "$work/count"
env -i JX_LIST_DIR="$work/input" "$work/count"
```

示例输出 2。构建后可更换输入目录。清空变量值返回 `readDir InvalidPath`，完全不设置变量则统计当前目录。

三条执行路径都核对了实际进程编号、非 UTF-8 工作目录和 4095、4096 字节的变量名。带执行权限但无解释器声明的纯文本文件返回 `IoError`，没有交给 shell。

Linux x86-64 复验还把描述符上限降到 12。三条执行路径分别循环 50 次，每轮读取目录、等待正常子进程并检查一次缺失程序，均无错误。

独立 ELF 的 wait4 和 getdents64 注入 EINTR 后重试成功。目录读取或关闭返回 EIO、fork 返回 EAGAIN、pipe2 返回 EMFILE 时均报告 `IoError`，后续各轮仍可运行。
