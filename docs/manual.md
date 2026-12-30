# JX 语法说明与操作手册

> **v0.16.0 新增**　`jx check` 和[编辑器](#jx-lsp)在运行前指出[写错的名称和参数个数](#写错的名称和参数个数)。`jx check --strict` 有警告时返回 1。编辑器提供快速修复。

> **v0.15.0 新增**　[REPL](#2-repl) 和[编辑器](#jx-lsp)显示标准库的参数、说明和示例，并标出当前参数。编辑器补全时自动加入 `import`，REPL 和 `jx check` 为写错的名称给出建议。

> **v0.14.0 新增**　动态库和 C11 导出的代码可以使用[结构体与类](#在导出的代码中使用结构体与类)，包括继承、接口、组合和闭包。

> **v0.13.0 新增**　动态库和 C11 导出的函数可以传入和返回[字符串数组](#字符串数组)，并[省略末尾的默认参数](#从-c-省略默认参数)。

> **v0.12.0 新增**　动态库和 C11 导出的函数可以把[错误返回给调用方](#返回错误)，不结束进程。

> **v0.11.0 新增**　[动态库](#生成动态库)和 [C11 导出](#导出-c11)的函数可以传入和返回字符串与一维数组。

> **v0.10.0 新增**　[禁止内存分配](#禁止内存分配)的 `--no-alloc` 选项。[REPL](#2-repl) 和 [jx-lsp](#jx-lsp) 增加输入提示与离线预测。

> **v0.9.0 新增**　[生成动态库](#生成动态库)：把 `export fn` 编译成 `.so` 或 `.dll`。

> **v0.8.0 新增**　[导出 C11](#导出-c11)。默认后端支持类的 `f64` 字段和[动态值中的 `u64`](#u64)，条件表达式保留所选分支的类型。

> **v0.7.0 新增**　[删除多余的数组越界检查](#数组越界检查的删除开发版)及检查报告。VM 与独立程序的 `fft`、`ifft` 结果[逐位相同](#stdnumeric-数值数组开发版)。

> **v0.6.0 新增**　[u64](#u64)、[信任边界](#信任边界开发版)报告、[REPL](#2-repl) 补全与着色。`jx-lsp` 只重新分析受改动影响的模块和函数。

> **v0.5.0 新增**　[可空标量](#可空标量)、[逻辑赋值](#逻辑短路和空值合并赋值)、[可选链](#可选链和空值合并)、[异常处理](#异常处理)、[Lambda](#lambda-表达式开发版)、[展开](#数组和动态对象展开)与[解构](#数组和对象解构)。

> **v0.4.0 新增**　安装包附带 [jx-lsp](#jx-lsp)。旧源码中的 `undefined` 请改为 `null`。判断动态对象的键是否存在请用 `JSON.has`。

> **v0.3.0 新增**　同步文件操作、程序参数、标准流、文本与字节处理、无符号范围检查和基础数学。文件操作可返回错误类别，写入新文件时保留已有目标。
>
> 用 `const data, err = readText(path, limit)` 读取文本。先判断 `err == null` 再使用 `data`。详见[限长文本读取](#stdfs-限长文本读取)。

> **v0.2.0 构建迁移**　`jx build main.jx -o app` 默认使用自研后端，直接生成 Linux x86-64 ELF。依赖旧构建方式的脚本可指定 `--backend=rust`，也可继续使用 `--aot=strict`。运行脚本的默认方式仍是 VM。

> **v0.1.11 不兼容变更**：相等和不等只写 `==` 和 `!=`，仍是严格比较。旧写法 `===`、`!==` 报 `JX2006`。运行 `jx fmt main.jx --migrate` 预览，确认后加 `--write` 写回。
>
> 标量 JIT 与自研 ELF 新增整数位运算、移位和余数。叶函数可以把常用值保存在寄存器中，比较结果仅用于紧邻分支时可以直接跳转。

> **v0.1.10**：标量 JIT 与无 libc 的标量 ELF 新增普通循环、循环跳转与直接自尾调用。新增可选热点编译；默认 VM、严格 AOT 和两种协程模式不变。

> **v0.1.7 新增**：计划任务在组内复用执行线程。`planReadScan` 和 `planRangeScan` 只读借用输入，`planWriteMap` 独占写入指定区间。失败或取消的分片不写回，其他成功分片仍可提交。VM 与严格 AOT 自动选择 AVX2 或标量计算。`jx update` 可刷新 Bash 补全。

> **v0.1.6 新增**：`jx check`、`--check-safety`、跨模块和区间借用、`defer` 与 `errdefer`、`std.math`、`std.ascii`、`std.resource` 和 `std.task`。后台任务支持受限标量变换、限时等待、取消和组内依赖检测，不支持任意闭包跨线程执行。

> **v0.1.5 新增**：单表达式函数、命名参数、`for in` 和区间、循环与参数解构、`class`、单继承、多接口、运行时多态和自动组合。严格 AOT 支持按调用点推断函数签名。`jx fmt` 默认只预览，只有加 `--write` 才会修改源码。原有 `function` 和 `struct` 写法仍可使用。

> **v0.1.4 迁移提示**：源文件和模块只接受 `.jx`，不再接受 `.js`。整数运算检查 `i32` 溢出，条件必须是布尔值，字符串与其他类型拼接请用模板或 `String(value)`。

本文对应所在源码提交或发行包中的 Linux x86-64 版本，使用 `jx --version` 查看版本号。JX 可以用字节码虚拟机（VM）运行 `.jx` 脚本，也可以把有明确类型的 `.jx` 子集编译成独立程序。它不是完整的 ECMAScript 或 Node.js 实现，也不隔离不可信代码；请只运行可信输入。

## 1. 命令行

下载对应版本的 `jx-vX.Y.Z-linux-x86_64-musl.tar.gz` 和 `SHA256SUMS`，核对压缩包的 SHA256 后解压。执行 `./jx --version` 确认版本。压缩包中的 `MANUAL.md` 是该版本的离线手册。

将 `jx` 放在 `PATH` 上，或在解压目录中用 `./jx` 代替下列命令中的 `jx`。运行脚本、标量 JIT 和默认构建均不需要 Rust。选择 Rust 参考后端时需要 `rustc` 和 musl 目标标准库。

| 命令 | 用途 |
| --- | --- |
| `jx` 或 `jx repl` | 启动使用 JX 语义的 REPL。 |
| `jx-lsp --stdio` 或 `jx lsp --stdio` | 启动[编辑器语言服务](#jx-lsp)，通过标准输入输出通信。 |
| `jx check 新版.proto [--against 旧版.proto]` | 检查 [Protobuf 定义](#protobuf开发版)，可同时核对新旧字段兼容性。 |
| `jx run 文件.jx` | 执行 UTF-8 源文件；也可省略 `run`，如 `jx 文件.jx`。不接受 `.js`。 |
| `jx run 文件.jx [--check-safety] -- 参数...` | 将分隔符后的原始参数交给程序。也支持 `jx 文件.jx -- 参数...`。独立程序直接接收参数。 |
| `jx -e 'print(6 * 7)'` | 按 JX 语义执行一段命令行源码，输出 `42`。裸表达式不自动打印。 |
| `jx build 文件.jx -o 输出路径` | 默认使用自研后端生成无 libc 的独立 Linux x86-64 ELF。输出路径必填，不能覆盖现有文件。 |
| `jx build 文件.jx --backend=jx -o 输出路径` | 显式选择自研后端。指定 `--target` 时必须写出此选项。 |
| `jx build 文件.jx --backend=rust -o 输出路径` | 选择 Rust 参考后端，调用 `rustc` 生成静态 musl 程序。 |
| `jx build 文件.jx --aot=strict -o 输出路径` | 兼容旧脚本。未指定 `--backend` 时选择 Rust。 |
| `jx build 文件.jx --backend=c [--header=输出.h] -o 输出.c` | 导出 C11 源码，可选生成头文件。见[导出 C11](#导出-c11)。 |
| `jx build 文件.jx --emit=shared [--target=x86_64-windows] [--header=输出.h] -o 库文件` | 生成 `.so` 或 `.dll`，供 C、Python 等调用。见[生成动态库](#生成动态库)。 |
| `jx build 文件.jx --backend=jx --target=x86_64-linux -o 输出路径` | 显式选择默认目标 Linux x86-64。`--target=名称` 仅适用于 `--backend=jx`，只接受一次。 |
| `jx build 文件.jx --link-static=文件 -o 输出路径` | 仅限 Linux x86-64 [C ABI 验证版](linux-c-abi.md#05-f1-静态和动态链接)自研后端，从一个目标文件或归档链接固定函数。 |
| `jx build 文件.jx --link-shared=文件 -o 输出路径` | 同一验证版可指定一个可信共享库。运行时依赖构建时解析的绝对路径及系统加载器。与静态选项互斥。 |
| `jx build 文件.jx --backend=jx --target=x86_64-windows -o 输出.exe` | 在 Linux x86-64 上交叉生成实验性 Windows x64 控制台程序。 |
| `jx build 文件.jx --backend=jx --target=aarch64-linux -o 输出路径` | 在 Linux x86-64 上交叉生成实验性 Linux AArch64 静态 ELF，支持下述整数、数组和具名对象。 |
| `jx build 文件.jx --backend=jx --target=aarch64-none-virt -o 固件.elf` | 从 Linux x86-64 生成带符号的 QEMU virt 裸机 ELF。使用下述工具提取复位镜像。 |
| `jx build 文件.jx -o 输出路径 --trust-report=记录.json` | 自研后端另写[构建记录](#构建记录开发版)：实际调用的系统服务、链接输入和从产物读回的动态依赖。记录文件不能已存在。 |
| `jx build 文件.jx -o 输出路径 --keep-checks` | 保留[已证明多余的数组越界检查](#数组越界检查的删除开发版)。默认构建 Linux x86-64 程序时会删除它们。 |
| `jx build 文件.jx -o 输出路径 --no-alloc` | 程序可能分配托管内存时拒绝构建并指出位置。见[禁止内存分配](#禁止内存分配)。 |
| `jx build 文件.jx -o 输出路径 --check-report=报告.json` | 自研后端另写[越界检查报告](#数组越界检查的删除开发版)：删除了哪些数组越界检查，其余为何保留。 |
| `jx run 文件.jx --jit [--jit-stats]` | 在准备模块时为可处理的函数生成本机代码，可将编译和实际调用次数写入标准错误。 |
| `jx run 文件.jx --jit-hot=N [--jit-stats]` | 按函数定义计数，第 N 次合格调用时尝试生成并执行机器码。N 为正整数。 |
| `jx run 文件.jx --isolated=N [--task-stats] 入口...` | 在 N 个隔离的 VM 工作线程上运行零参数入口，允许取走未启动任务。 |
| `jx run 文件.jx --coroutines 入口名...` | 按依赖顺序初始化模块，再按命令行顺序调度一组零参数函数。 |
| `jx check 文件.jx [--explain] [--strict]` | 不执行程序，检查可证明的容器循环引用，并对[写错的名称和参数个数](#写错的名称和参数个数)给出警告。`--explain` 显示别名和直接读取位置。 |
| `jx fmt 文件.jx` | 预览排版改动，`--write` 才写入。用 `jx fmt --help` 查看全部选项。 |
| `jx update --check` | 联网检查是否有更新的稳定版；只获取校验清单，不下载程序，也不修改安装。 |
| `jx update` | 仅在有更高的稳定版时更新当前程序，不会自动降级；同时刷新用户级 Bash 补全。 |
| `jx completions bash` | 将 Bash 自动补全脚本输出到标准输出；目前只支持 Bash。 |
| `jx --help` / `jx -h` | 显示命令行用法。 |
| `jx --version` / `jx -V` | 显示版本。 |

`--backend` 只能指定一次。与 `--aot=strict` 同时使用时，显式后端优先，顺序不限。构建失败直接报错，不会自动改用另一后端或 VM。两种后端都支持 `--check-safety`。

文件和 `-e` 会先解析整段源码；语法错误会在执行前报告。错误通常带有来源、行号和列号（`-e` 的来源显示为 `<eval>`）；命令失败时返回非零状态。

### 编译与运行排错、复现

默认错误写到标准错误，例如 `main.jx:1:26: remainder by zero`。程序已经产生的标准输出保留。用 `--diagnostic=json` 获取单行 JSON，选项放在子命令前。

```sh
# main.jx 内容：
# fn f(x:i32):i32 {return 5%x}
# print(f(0))
jx --diagnostic=json run main.jx --jit
jx --diagnostic=json build main.jx --backend=jx -o ./app
./app
```

`run`、直接运行 `.jx`、`check`、`-e` 和 `build` 可用。两种 AOT 都在构建时选定诊断格式。即使移走源码或重命名可执行文件，运行时仍能报出原始位置。成功时不额外输出诊断。

| 字段 | 含义 |
| --- | --- |
| `version`、`mode` | JX 版本、选用的模式。`jit` 和 `jit-hot` 不证明出错函数进入了机器码。 |
| `phase` | `file` 文件级问题、`compile` 编译与检查、`runtime` 执行、`driver` 选项或工具链错误。 |
| `source`、`line`、`column` | 出错文件的显示名、行、列。行列从 1 起，按 Unicode 标量计列；无位置时为 `null`。控制字符会转义。 |
| `code`、`message`、`hint` | 错误码、原因和建议。未分类用 `JX0000`；没有可靠建议时 `hint` 为 `null`。 |
| `severity` | 仅 `check` 的警告，值为 `warning`。错误没有此字段。 |
| `suggestions` | 仅 `check`。写错的名称、模块名或导出名的改法，每项含名称 `name` 和要导入的标准模块 `from`。`from` 为 `null` 时直接改名。没有建议时为空数组。 |
| `repro` | 按顺序列出参数数组。依赖出错仍从入口执行；独立程序给出重新构建和运行两步。无可用步骤时为空。 |

例如上面的两次运行均在 `main.jx:1:26` 报 `JX1002`，应检查 `%` 右侧是否为零。`JX1001` 表示整数溢出，`JX1003` 表示移位次数越界。`JX2005` 表示部分原生编译路径的类型不匹配。

复现时使用相同版本、工作目录、源码、依赖和输入。先检查 `repro`，只对可信代码逐条传参，不交给 shell 解析。构建成功才运行，若 `./jx-repro` 已存在，请同时换掉两步中的路径。

诊断不保存源码快照、环境变量、输入数据或调度顺序，不能保证并发错误必现。`-e` 不回显整段源码用于复现。分享前检查文件路径、标识符和命令参数。JSON 模式下 JIT 失败时不另打印统计行。

### 两个交叉目标共用的数组和对象（开发版）

在 Linux x86-64 上使用[采样示例](../examples/cross_target.jx)构建两个程序。运行时分别使用 Linux AArch64 环境和 Windows x64 环境。

```sh
jx build examples/cross_target.jx --backend=jx --target=aarch64-linux -o samples.arm64
jx build examples/cross_target.jx --backend=jx --target=x86_64-windows -o samples.exe
```

示例保留数组引用，通过结构体追加数据，再从原引用读取。两种产物的输出相同。

```text
784 false 41 4 5 39
39 40 true false 8
4 2 -5 9 9 true true
true true
```

| 能力 | 适用范围 |
| --- | --- |
| 数组 | 一维 `i32` 和 `bool` 定长、动态数组。支持索引、写入、长度、跨函数传递和返回。动态数组支持 `push` 与 `pop`，扩容保留别名 |
| 对象 | `struct` 和类可保存上述数组、整数和布尔值，Windows 目标还可保存 `f64`。支持字段更新、身份比较、方法和调用布局一致的接口分派。具名对象引用只能在构造时写入字段 |
| 标准库 | `std.math` 的整数 `min`、`max`、`abs`、`clamp`、`isEven`、`isOdd`，以及 `std.os.processId()` |
| 限制 | 不支持动态对象字面量、嵌套数组、浮点数组、`i64` 字段、需要分批暂存的大型表达式数组。请打印字段和元素，直接打印容器会在构建时失败 |

使用数组或具名对象的程序共用 8 MiB 数据区。每次新建对象、数组和扩容都计入用量，旧空间在进程结束时统一回收。循环中请尽量复用已有数组。

容量不足时，程序报告 `aggregate storage exhausted`、源码行列并以状态 1 退出。详见[目标布局和验证](target-platforms.md#05-t1-数组对象和进程编号)。

### 交叉生成 Windows x64 PE（实验）

在 Linux x86-64 上从仓库根目录构建示例。只有离线手册时，可自行保存 `print("JX", 6 * 7)` 为 `answer.jx` 并替换命令中的源码路径。

```sh
jx build examples/answer.jx --backend=jx --target=x86_64-windows -o answer.exe
```

构建直接生成 PE32+，无需 MinGW 或 Windows SDK。将 `answer.exe` 复制到 Windows x64，在 PowerShell 中运行 `.\answer.exe`，预期输出 `JX 42`。程序只导入系统的 `KERNEL32.dll`，无需 JX、源码或 Rust。当前执行结果来自 Wine，原生 Windows 尚待验收。

- 支持 `i32`、`bool`、`f64`、字符串字面量及其长度、分支、循环、模块变量、直接调用、尾调用、`print` 和标量清理。运行时算术错误保留源码位置，退出码为 1。
- 标准输出与错误输出按 UTF-8 写入，换行用 LF。重定向可保留原始字节，终端显示取决于当前代码页。
- 支持上表中的数组和对象。需要通用堆、并发或未适配的标准库服务时，编译会报错并保留已有输出文件。

### 交叉生成 Linux AArch64 ELF（实验）

在 Linux x86-64 宿主上保存以下程序为 `sum.jx`。

```jx
fn add(a:i32, b:i32):i32 => a+b
print(add(20, 22))
```

```sh
jx build sum.jx --backend=jx --target=aarch64-linux -o sum.arm64
qemu-aarch64 ./sum.arm64
```

构建不需要交叉工具链或 QEMU。第二条命令使用 QEMU 用户态执行器，预期输出 `42`。产物依赖 Linux 系统调用。JSON 复现命令里的 `./jx-repro` 也需在目标环境执行。

- 支持 `i32`、`bool`、整数算术和位运算、比较、分支、循环、标量模块变量、函数调用、尾调用与 `print`。整数溢出、取余零和移位越界保留源码位置。
- 内部调用最多传 8 个字，数组或对象引用各占一个字，缺省参数掩码也占用字。单帧上限 2048 字节，包含返回地址、局部变量、中间值和对齐。模块区共 512 个单元。
- 支持上表中的数组和对象。目前不支持浮点、字符串、延迟清理或并发。构建遇到不支持的操作会报错，已有输出保持不变。后续章节中的本机 ELF 功能和容量均指 x86-64。

### 禁止内存分配

`--no-alloc` 在编译期保证程序不使用托管内存，适合裸机和对内存用量有要求的程序。它只用于默认的 JX 后端，适用于全部目标，不改变生成的程序。

```sh
jx build examples/virt_math.jx --backend=jx --target=aarch64-none-virt --no-alloc -o math.elf
```

| 类别 | 说明 |
| --- | --- |
| 允许 | 数值、布尔、字符串字面量及其长度和比较、模块变量、函数、循环、`print`、`defer`、`std.math` |
| 拒绝 | 数组、结构体和类、动态对象、可空值、闭包、字符串拼接、切片和转换、异常处理、JSON、后台任务，以及返回字符串或数组的标准库函数 |
| 检查范围 | 从入口能调用到的全部代码，包括永远不会执行的分支。没有被调用的函数不检查；裸机目标更严格，这类函数也会被拒绝 |

报错指向第一处，例如 `main.jx:2:18: JX backend: x86_64-linux: --no-alloc: this array needs managed memory`。输出文件不会生成。

这项检查只针对托管内存。调用栈和固定大小的数据区仍会占用内存，操作系统装载程序时也会映射内存。

### QEMU virt 裸机启动（实验）

从项目根目录构建。需要 `jx`、Python 3 和全系统模拟器 `qemu-system-aarch64`。程序的入口为 `fn main(input:i32, initial:i32, zero:i32):i32`。三个参数依次来自串口输入字节、从 Flash 复制到 RAM 的初值 40 和清零区的首字。

```sh
jx build examples/virt.jx --backend=jx --target=aarch64-none-virt -o virt.elf
python3 -B tools/virt_image.py virt.elf -o virt.bin > layout.json
qemu-system-aarch64 -machine virt,secure=off,virtualization=off -cpu cortex-a53 \
  -smp 1 -m 128M -nodefaults -display none -serial stdio -nic none -bios virt.bin
```

串口出现 `>` 后输入一个原始字节。发送 `0x02` 得到 `42`，按数字键 `2` 发送的是 `0x32`，得到 `90`。固件以单独一行 `.` 表示成功，`!` 表示受控错误，随后等待复位。可在另一个终端中停止模拟器。

用下列命令自动发送二进制输入并检查复位、结果区和清理顺序。报告路径须未被占用。

```sh
python3 -B tools/virt_probe.py --jx "$(command -v jx)" --out virt-report.json
```

开发版可将第一行的源码换成 [`examples/virt_math.jx`](../examples/virt_math.jx)。样例将串口字节与初值 40 比较，输出较小值、较大值和差值的奇偶性。返回值是差的绝对值，限制在 0 到 40，写入 RAM 结果区。

| 原始字节 | 串口输出（随后为 `.`） | 返回值 |
| --- | --- | --- |
| `0x01` | `1 40 false true` | 39 |
| `0x28` | `40 40 true false` | 0 |
| `0xff` | `40 255 false true` | 40 |

裸机支持 `std.math` 的 `i32` 函数 `min`、`max`、`abs`、`clamp`、`isEven`、`isOdd`，以及 `print`、`defer print` 和 `errdefer print`。运行时首个错误的位置保存在结果区。

此配置没有通用堆、线程、文件、标准流、进程或时钟服务。串口由固件直接驱动。编译器拒绝任意延迟函数和非尾递归，可输出 JSON 诊断。栈为 64 KiB，Flash 为 1 MiB，模块单元共 512 个。

[资源边界与复位测试](target-platforms.md#05-t2-裸机整数数学与资源上限)覆盖上述 QEMU 配置。实体板仍待验证。

运行以下命令可将数学样例的 3 个采样字节扩展为全部 256 种输入。工具先按整数公式核对 VM，再与固件逐项比较。加上其余 7 个固件，共启动 274 次。

```sh
python3 -B tools/virt_probe.py --jx "$(command -v jx)" --all-inputs --out virt-all.json
```

### 标量 JIT 和本机 ELF

将以下内容保存为 `answer.jx`：

```jx
fn add(a:i32, b:i32): i32 { return a + b }
print(add(20, 22))
```

```sh
jx run answer.jx --jit --jit-stats
jx build answer.jx -o answer
./answer
```

两次输出 `42`。JIT 成功时另在标准错误显示 `jit: compiled=1 calls=1`。

可编译跨模块的纯标量调用图，包括普通递归。导入别名共享定义的热点计数，同名函数各自计数。

含打印、清理或不受支持调用的函数仍用 VM。系统禁止可执行映射时退回 VM，机器码执行中出现的算术错误直接报告，不重试。

将 `--jit` 换为 `--jit-hot=2`，上例只调用一次，显示 `compiled=0 calls=0 cold=1 declined=0 bytes=0`。两种模式都在准备模块时构造候选 IR，热点模式推迟机器码生成和执行页分配。

| 热点统计 | 含义 |
| --- | --- |
| `compiled` / `calls` | 累计安装的入口数 / VM 实际进入机器码的次数。组内调用和尾跳不另计。 |
| `cold` | 达到阈值前交给 VM 的合格调用数。VM 里的递归调用也可能触发编译。 |
| `declined` | 达到阈值但未能安装的定义数。失败后不再重试；不含不支持的函数。 |
| `bytes` | 同时驻留的执行页字节数峰值，按 4096 字节对齐，不含 IR 或数据页。 |

两种模式均最多同时保留 256 个入口。热点模式执行页上限为 1 MiB，满后不驱逐已有代码。定义释放时归还入口容量；最后一个需用调用帧的入口释放时归还共享数据页。不跨进程复用。

共享子集：显式 `i32`、`i64`、`f64`、`bool` 参数和返回类型，最多四个必选参数；局部绑定、整数加减乘、负号、有符号比较、条件表达式、`if`、块和返回。

标量 JIT 每个函数最多有 256 个虚拟槽（含参数和中间值）。分配后的局部存储上限为 1024 字节，`i32` 和布尔值各占 4 字节，`i64` 和 `f64` 各占 8 字节。

活跃区间互不重叠的同类型标量可以复用空间。不支持的 JIT 调用由 VM 执行。

整数还支持 `&`、`|`、`^`、`<<`、`>>`、`>>>` 和 `%`。`>>` 保留符号，`>>>` 左侧补零。`i32` 移位范围为 0–31，`i64` 为 0–63。

整数取余的除数为零时报错。最小整数对 -1 取余时，`i32` 报溢出，`i64` 得到 0。内置 `/` 产生 `f64`，不能直接用于 `i64`。

浮点路径支持 `+ - * / %`、一元负号、与整数混合比较和 `i32` 到 `f64` 的提升。`NaN` 与任何数做 `==` 或大小比较均为假，`!=` 为真。显式 `i32` 变量、普通参数和返回值只接受范围内的整数，不能截去小数部分。

任一操作数是浮点数时，`%` 按向零截断的商求余，结果保留被除数的符号。例如 `-5.5 % 2` 得到 `-1.5`，`1 / (-4.0 % 2)` 得到 `-Infinity`。浮点数对零求余得到 `NaN`。

JIT 可以把浮点结果交给 VM 打印。自研 ELF 的 `print`、`String(x)` 和模板插值与 VM 一样使用不含指数的十进制文本。两种零都显示为 `0`，非有限值显示为 `NaN`、`Infinity` 或 `-Infinity`。

Rust 严格 AOT 支持整数和显式数值转换。浮点签名、浮点数组与直接使用浮点字面量仍受限。

可以更新局部 `let` 和参数，不能修改 `const`。支持 `for i in lo..hi` 的整数半开区间、嵌套和提前返回。两个端点从左到右只求值一次；修改 `i` 不会改变步进。暂不支持双变量遍历。

另支持 `while`、`do…while`、传统 `for`。`break` 退出最近的循环；`continue` 跳到该循环的步进或条件判断。直接返回本函数的调用可复用栈帧，包含条件表达式的尾支。先按顺序计算所有实参，再更新形参。

```jx
fn total(n:i32):i32 {
    let sum = 0
    for i in 0..n { sum = sum + i }
    return sum
}
print(total(10))  // 45
```

标量 JIT 的普通调用深度上限为 1024，包含已有 VM 调用。没有待执行清理时，同返回类型的直接尾调用可复用当前帧，包括互递归。JIT 需要可达的返回值出口，每个调用图最多 64 个函数。

自研 AOT 也接受可能由受检运算报错的尾调用环。例如 `return f(n+1)` 会在加法溢出时报告运算位置。允许编译不保证一定终止。

若函数仅执行 `return f(n)`，既没有返回值出口，也没有可检测的错误出口，自研后端会拒绝编译。Rust 参考后端可能接受此类程序，执行时可能永不返回。

```sh
jx run examples/recursion.jx --jit --jit-stats
jx build examples/bench/cleanup.jx --backend=jx -o cleanup && ./cleanup
```

两条路径都支持 `switch` 和局部定长整数数组。JIT 还支持局部定长或动态 `f64` 数组。每次执行声明都重新初始化元素，别名共享更新，递归调用拥有各自的数组。

JIT 将数组长度和预留元素计入 1024 字节帧预算。动态 `f64[]` 可在容量可确定时执行 `push`、`pop`。跨帧传递、循环内无界增长或超出预算时由 VM 执行。

`--backend=jx` 按依赖顺序初始化各源码模块，支持导入别名和部分类型特化，最多 65536 个函数实例。前向或自引用只在实际读取未初始化的绑定时报错。输出不依赖源码、解释器或 libc。

- x64 独立 ELF 与 PE 的函数按各自 16 字节对齐帧大小推进数据竞技场。普通槽占 4 字节，`i64` 与 `f64` 槽占 8 字节；不再有 64 KiB 单帧上限。编译器按[生命周期](native-backend-plan.md)复用同类型存储。
- 独立 x64 按字节检查参数、缺省掩码和完整物理帧。实例方法接收者占一个参数；每 32 个可缺省参数另需一个 4 字节掩码。最大帧决定 1025 层竞技场预算，超过目标 32 位数据空间时在发布前拒绝。JIT 仍使用 1024 字节固定帧。
- 具名实参按源码顺序求值，之后检查参数，最后在选定实现的定义模块里依次求缺省值。继承的默认表达式保留原定义文件位置。支持标量、文本、部分数组与记录默认值，以及单层数组和对象参数解构。
- UTF-8 文本支持拼接、内容相等、`.length`、索引、`slice`、`indexOf`。位置按 Unicode 标量计算。模板与 `String` 接受整数、布尔、文本和一维整数数组。数组在该插值处转为文本，后续修改不改变已生成的内容。
- 文本常量驻留在只读池中。动态文本按引用计数管理，单页记录释放后可复用，多页记录直接归还系统。分配失败会在原位置报错并执行清理。
- 独立 ELF 的定长与动态数组支持整数、浮点数、布尔、文本、记录及嵌套布局。每次求值分配独立存储，传参、返回和尾调用保留别名；重新绑定不会改变旧数组。动态数组支持 `push`、`pop`，扩容不改变身份。
- 数组、文本和整数区间支持 `for value, index in source` 和单变量形式。区间端点各求值一次，修改循环变量不改变游标。初始长度限定数组遍历上限，元素逐次读取。支持部分标量、字段、整数数组元素及区间借用，检查身份、重叠和边界。
- 支持跨模块全局绑定、`struct`、类、继承、部分接口及组件转发。构造参数按源码顺序求值，字段按声明布局存放。方法和 `compareTo` 可按实际布局分派。无返回值的方法在 Linux x86-64 上返回 `null`。对象相等仍比较身份。
- `std.compare` 的 `deepEqual` 按内容比较受支持的数组和记录。每次最多检查 65,536 对值，含容器比较的程序额外预留 3.25 MiB 虚拟内存。
- 记录和数组按引用计数管理。写入引用前检查是否成环，失败不提交写入。检查和回收用对象自身的临时链接，不随对象图深度递归消耗系统栈。
- `std.math` 支持整数 `min`、`max`、`isEven`、`isOdd`；支持 `std.ascii` 全部五个函数。多参数 `print` 可含整数、布尔、文本、相应的一维数组和二维整数数组。
- `defer`、`errdefer` 支持打印和直接位置参数调用。登记时保存值，按块逆序执行。清理函数可嵌套 16 层，每层有独立的普通调用深度上限。
- `std.resource` 支持缓冲区、多读或独写租约、关闭、状态查询和所有权交接。转移后旧别名不可再借用；临时租约在消费后释放，局部绑定的最后引用按词法顺序与清理交错释放。
- `print` 可输出具名记录、类实例和实例数组。按实际实例的字段顺序显示，跳过私有组件。共享子项在每个出现位置显示，遍历不随图深度增长系统栈。
- `std.task` 支持同步单槽交接、`parallel`、`parallel all`、独立扫描与映射线程、计划任务及依赖、截止时间、取消和分区写回。只允许通过检查的封闭标量函数进入工作线程。
- 支持[混合元素数组](#混合元素数组)。需要专门清理的资源句柄不能混入这类数组。参数布局不同的虚调用仍不支持。

```sh
jx build examples/mixed_ranges.jx --backend=jx -o mixed && ./mixed
# 15 11
# 6 4
```

在 Linux x86-64 上，JIT 代码页通过系统调用分配、保护和释放。写入时不可执行，运行时不可写。较大函数的 IR 校验表使用不可执行的临时页，每次校验最多 8 MiB。`jx` 宿主仍由 Rust 构建，发布版仍含静态 musl。发布版用内置分配器管理不超过 32 KiB 的小对象：释放的块留给本进程各线程重用，不归还系统，因此峰值内存略高于 musl 自带的分配器。

### 单线程协程（实验）

```jx
fn producer() { print(1); yieldNow(); print(3); return 0 }
fn consumer() { print(2); awaitTask(0); print(4); return 0 }
```

保存为 `tasks.jx`，执行 `jx run tasks.jx --coroutines producer consumer`，依次输出 1、2、3、4。指定 1 至 1024 个零参数函数，位置从 0 编号，同名入口可重复。模块先初始化一次。任务共享模块变量，各自持有调用栈、迭代位置和清理记录。

| 协程内的调用 | 行为 |
| --- | --- |
| `yieldNow()` | 把当前任务放到就绪队尾；恢复时返回 `true`。不主动让出的计算不会被抢占。 |
| `awaitTask(i)` | 等待第 `i` 个入口完成清理，再排队恢复并返回 `true`。已完成的目标仍让出一次。越界、自等或闭环报错。 |
| `cancelTasks()` | 以错误停止整组，不再恢复挂起任务。未完成的任务按入口逆序清理，各自按登记逆序执行，保留首错。 |

可以导入本地模块和标准库。入口可以是主文件定义的零参数函数，也可以是导入的零参数函数。导入时若起了别名，命令行使用别名。所有模块都不能使用借用语法。

例如把以下两个文件放在同一目录，执行 `jx run main.jx --coroutines start tick`。先输出 `ready`，再输出 `done`。

```jx
// jobs.jx
export fn work() { sleepMs(10); print("done"); return 0 }
```

```jx
// main.jx
import { work as start } from "./jobs"
fn tick() { print("ready"); return 0 }
```

同名用户函数优先。协程操作只能在任务执行中挂起。模块初始化和清理回调不能挂起。入口返回值丢弃。

同步调用仍会占用调度线程。等待输入用 `awaitStdinByte` 或 `pollStdinByte`，启动子进程用 [`spawnProcess`](#在主循环里轮询子进程与标准输入)。网络等待见 [`std.net`](network.md)。

协程内不能进入 `parallel`。不提供多线程迁移或计时抢占，不能与 `--jit` 或 `--jit-hot=N` 同时使用。

#### 定时等待与非阻塞字节流（开发版）

用 [字节样例](../examples/async_bytes.jx) 在 Linux x86-64 上运行两个任务。读者让出执行权后，计算任务先打印 42。读者写回原始字节、打印数值并完成清理，最后计算任务从 `awaitTask(0)` 恢复。

```sh
printf A | jx run examples/async_bytes.jx --coroutines reader compute
# 42
# A
# 65
# reader done
# joined
```

| 调用 | 返回值 |
| --- | --- |
| `sleepMs(ms)` | 到期后排队恢复，返回 `true`。传 0 也会让出一次。 |
| `awaitStdinByte(ms)` | 读取一个原始字节，返回 0 至 255。流结束返回 `-1`，超时返回 `-2`。 |
| `awaitStdoutByte(byte, ms)` | 写出一个字节，成功返回 `true`，超时返回 `false`。不自动添加换行。 |

时长为非负 `i32` 毫秒，写入值为 0 至 255 的 `i32`。I/O 传 0 时立即尝试一次。正时限按单调时钟计算，调度器检查时若已到期就返回超时。超时不取消其他任务。

同一方向按登记顺序处理，结果进入就绪队尾。取消整组时不再恢复任务，已经读写的字节不会回滚。流错误会报告调用位置并触发清理。普通 `print` 仍是同步输出，写端可能阻塞时请使用 `awaitStdoutByte`。

字节流支持 Linux x86-64 的管道、流式套接字、终端和 `/dev/null`。管道与终端需能通过 `/proc/self/fd` 重新打开。终端保留原行规程。普通磁盘文件不支持异步等待。这些调用不适用于 `--isolated`、JIT 或 AOT。

详见[事件循环与验收](host-services.md#06-b1-协程事件循环)。

### 隔离 VM 工作线程（实验）

```jx
fn work() { defer print(45); yieldNow(); return 0 }
fn report() { awaitTask(0); awaitTask(1); print("done"); return 0 }
```

保存为 `jobs.jx`，执行 `jx run jobs.jx --isolated=2 --task-stats work work report`。应输出两行 `45`，最后一行 `done`。可选统计写到标准错误：线程数、完成数和实际窃取数。窃取数可为零。

- 指定 1 至 32 个线程、1 至 1024 个零参数入口。每个线程由同一份源码快照建立私有 VM。只允许函数声明；禁止顶层初始化、全局变量、导入、借用、方法和 `parallel`。所有函数都会预检，包括未调用的函数。
- 入口先按编号轮流分配，空闲线程可以从其他队列取走未开始的入口。第一次领取之后，局部值、挂起帧、恢复和清理都留在原线程。入口返回值丢弃，不传递 VM 对象。
- `awaitTask(i)` 等待目标完成清理。不保证无依赖任务的输出顺序，也不保证全组 FIFO。单线程共享模块变量的程序仍应使用 `--coroutines`。
- 等待环、执行错误或 `cancelTasks()` 停止后续领取。已执行的代码不会回滚；运行中的任务到协作点才会停止。各线程按入口编号逆序清理未完成任务，保留组内首错，等待全部线程退出。不抢占无让出点的死循环。

### 可选静态检查

```sh
jx check main.jx
jx check main.jx --explain
jx run main.jx --check-safety
jx build main.jx --aot=strict --check-safety -o app
```

`check` 只读 `.jx` 入口和它的依赖，先做模块链接、静态分析和 VM 编译准备，不执行任何模块初始化，也不调用 rustc。`run` 和 `build` 可显式加 `--check-safety`：发现冲突时在执行或生成文件前失败，成功时不额外打印分析结果。不加选项时保留原有行为。这些选项从 v0.1.6 起可用。

```jx
const items = [0]
const alias = items
alias[0] = items
```

这里 `alias` 与 `items` 是同一个数组。检查会在第 3 行报告 `array assignment would create a cycle` 并指出第 1 行的数组来源。还检查对象或结构体字段写入和已知数组的 `push`，包括经其他容器间接引用自身的情形。判断以**执行到该操作**为前提：未调用的函数体、不能排除的分支也会分析。已知布尔值的未选分支可以跳过。

`--explain` 列出文件、行列、所在函数或 `<module>`、可追踪的来源和词法绑定的最后直接读取。位置以语句或条件为单位，不保证是该语句里最后一个子表达式的位置。不同分支可以各有最后读取；`before reassignment` 表示重绑定前旧值的最后读取。别名、容器、返回值或其他函数可能仍持有该数据，**不能把最后直接读取当作释放指令**。

#### 写错的名称和参数个数

`check` 对运行到该处必定出错的名称和调用给出警告，包括从未执行的函数和分支：

```text
$ jx check main.jx
main.jx:3:7: warning: unknown function 'sqr'
  Did you mean sqrt?  import { sqrt } from "std.math"
main.jx:5:7: warning: 'add' expects 1 to 2 arguments, got 3
safety: 1 module, 2 bodies, 9 reachable nodes; no proven container cycle; runtime checks retained
```

| 项目 | 说明 |
| --- | --- |
| 检查 | 未知的函数和变量，函数、类和标准库函数的参数个数，命名参数的名称 |
| 不检查 | 对象的方法和属性、含展开的调用 `f(...xs)` 的个数、参数类型 |
| 退出码 | 有警告仍为 0。加 `--strict` 后有警告时为 1，可用于 CI |
| 输出 | 警告写到标准错误，最多 50 条，其余只报条数。JSON 每条一行，含 `"severity":"warning"` |

[编辑器](#jx-lsp)也显示这些警告，并提供快速修复。`jx run`、`jx -e`、`jx build` 和 REPL 不显示，程序仍在执行到该处时才报错，可以用 `try` 捕获。`sleepMs` 等只在 `--coroutines` 下可用的函数视为已知。

#### 信任边界（开发版）

`--explain` 最后按源文件列出信任边界：程序在哪里离开纯 JX 计算。标准模块属于运行时，不单独列出，在调用处记录。

```text
main.jx:13:23: load: calls readText from std.fs (file system)
main.jx:21:23: <module>: raw read of 'left' through the borrow of a range of 'a' at 19:18
main.jx: trust boundary: file system, raw access
pure.jx: trust boundary: pure JX
```

| 类别 | 记录的调用或访问 |
| --- | --- |
| `raw access` | `raw p[i]` 的读写，注明所借的元素、区间或字段及借用位置；形参借用由调用方提供 |
| `file system` | `readText`、`writeTextNew`、`replaceTextIfUnchanged`、`makeDir`、`removeDir`、`readDir`、`currentDir` |
| `environment` | `getEnv` |
| `process` | `processId`、`argCount`、`arg`、`setExitCode` |
| `child process` | `runProcess`、`spawnProcess`、`tryWait`、`readOutput`、`readErrorOutput`、`kill`、`closeProcess` |
| `standard streams` | `readStdin`、`pollStdinByte`、`writeStdout`、`writeStderr` |
| `clock` | `unixMillis`、`monotonicNanos` |
| `OS random` | `secureI32` |
| `network` | `std.net` 的全部函数 |
| `terminal` | `std.tui` 中打开屏幕、绘制、读取事件等交互函数；只生成文本的 `panel`、`chart` 等不计 |
| `C ABI` | 验证构建中的 `std.abiProbe` |

- `raw` 访问仍受借用、边界、类型和溢出检查约束，不表示任意外部内存。
- `print` 和运行错误输出由运行时完成，不计入。`joinPath`、`RandomV1`、`formatUtc` 和模拟寄存器等纯计算也不计入。
- 记录只来自源码，不说明构建时链接了哪个库，也不说明运行时实际装入的内容。构建结果见下文的构建记录。

#### 构建记录（开发版）

默认 JX 后端的 `jx build` 可加 `--trust-report=REPORT`，另写一份 JSON 记录。Rust 和 LLVM 后端不支持此选项。

```sh
jx build main.jx -o app --trust-report=app.trust.json
```

```json
{
  "version": 1,
  "source": "main.jx",
  "platform": "x86_64-linux",
  "backend": "jx",
  "services": [
    {"name": "readText", "boundary": "file system"}
  ],
  "link": null,
  "dynamic": {
    "interpreter": null,
    "needed": [],
    "imports": []
  }
}
```

| 字段 | 内容 |
| --- | --- |
| `platform` | 构建目标，如 `x86_64-linux`、`x86_64-windows`、`aarch64-linux` |
| `services` | 产物实际调用、会离开运行时的标准函数，类别与上表相同。加载了模块但未调用的函数不列 |
| `link` | 验证构建中 C ABI 调用使用的输入：内置 `probe.o`、目标文件、归档或共享库，以及每个符号来自的归档成员。无此类调用时为 `null` |
| `dynamic` | 从生成的 ELF 或 PE 读回的程序解释器、`DT_NEEDED` 和 Windows 导入表 |

- 写入前核对：`dynamic` 必须与链接步骤的记录一致，静态链接的代码节必须出现在产物中。不一致时构建失败，两个文件都不发布。
- 记录文件已存在时保留原文件，也不发布程序。程序路径已存在时保留原程序，并删除刚写的记录。
- 记录只描述构建结果。共享库由系统加载器在启动时装入，替换同一路径的库后，运行时装入的内容可能不同。

#### 数组越界检查的删除（开发版）

默认 JX 后端构建 Linux x86-64 程序时，会删除已证明不可能失败的数组越界检查。每一处都由两个互不共用规则的步骤分别确认，任何一步不能确认就保留检查。输出、错误和位置不变。

| 选项 | 作用 |
| --- | --- |
| `--keep-checks` | 保留全部检查，用于排查和对照。程序更大，数组密集的循环可能更慢 |
| `--check-report=REPORT` | 逐条列出数组越界检查是否已删除，以及依据或保留的原因 |

其他目标、JIT 和 VM 不删除检查。

```sh
jx build main.jx -o app --check-report=app.checks.json
```

```json
{
  "version": 1,
  "source": "main.jx",
  "platform": "x86_64-linux",
  "removed": 1,
  "kept": 1,
  "redundant": 1,
  "checks": [
    {"file": "main.jx", "line": 3, "column": 36, "access": "read", "removed": true, "redundant": true, "reason": "index is compared with this length"},
    {"file": "main.jx", "line": 7, "column": 12, "access": "read", "removed": false, "redundant": false, "reason": "index range is unknown"}
  ]
}
```

| `reason` | 含义 |
| --- | --- |
| `index range is below the minimum length` | 下标上界小于已知的最小长度 |
| `index is compared with this length` | 条件或先前通过的检查表明下标小于该数组的长度 |
| `never reached` | 分析认为执行不到 |
| `proven when building` | 报告的分析未能证明，但构建时的两个步骤都已确认 |
| `index may be negative` | 保留：不能证明下标非负 |
| `index may reach the length` | 保留：不能证明下标小于长度 |
| `index range is unknown` | 保留：两者都不能证明 |
| `analysis budget exceeded` | 保留：函数过大，分析中止 |

- `removed` 表示程序中已没有这处检查，`kept` 是其余检查的数量。
- `redundant` 来自另一个较慢的分析，只用于报告。它为 `true` 而 `removed` 为 `false` 时，检查仍保留。
- `line`、`column` 与越界时的运行错误位置相同。只列源文件，不列标准模块。
- 同一位置因泛型等原因生成多份代码时，每一份都删除才算已删除。
- `pop`、可能执行 `pop` 的调用和清理动作会使已知长度失效。
- 字符串下标、缓冲区和动态值的下标检查不在报告中。
- 报告文件已存在时保留原文件，也不发布程序。

检查器可以跟踪跨模块的实时绑定、部分函数对参数及全局变量的修改、返回的嵌套引用和默认值。具体接收者已知时，还能跟踪重写、接口调用、`super` 和组合转发。比如：

```jx
class Shelf(rows) {
    first() => rows[0]
}
const item = {}
const shelf = Shelf([item])
shelf.first().owner = shelf
```

最后一行会成环：`shelf` 已经通过 `rows[0]` 持有 `item`，`first()` 返回的是这个对象本身。改成 `shelf.first().label = "A"` 则允许。`--explain` 中的 `beyond the callee frame` 表示返回值可继续在调用者中使用，并不表示复制或转移了所有权。

`--explain` 还会对每次展开的调用对照函数摘要（开发版，仅观察）。摘要只记录被调函数通过形参、模块绑定写入的内容，以及无法确定效果的位置。`summary of 'f' agrees with expansion` 表示两者结论相同；`is less precise` 表示摘要知道的更少；`does not apply` 给出原因，例如实参可能互为别名。末尾两行分别汇总小型摘要和通用摘要的对照次数。通用摘要用不动点求解器为任意函数（含循环）生成，只记录可能的写入，自身不报告环。

展开不了的调用（循环、大型函数、过深或递归的调用）改用被调函数的通用摘要：只遗忘它可能写入的字段，其余已知关系保留。`call effects taken from the summary of 'f'` 表示采用了摘要；摘要内部仍有无法确定的调用时显示 `contains unresolved call effects`，与原来一样遗忘全部已知关系。保留下来的关系在每条路径上都成立，因此可能报告原先发现不了的真实环。互相递归的函数反复计算到效果不再增加为止。

成功仅表示未证明存在这样的循环，不是类型正确、无数据竞争或无死锁的证明。动态下标或遍历有多个可能目标时，不能只因其中一个目标冲突就拒绝。一般循环、递归、无法确定的分派和过长的调用链可能只能部分追踪；未能证明的情形保留原有动态检查。检查有独立工作量上限；超限会报告 `safety analysis limit exceeded`，不会假装检查成功。此项可选检查不控制下面的局部借用规则。

### 局部安全借用

```jx
fn swap(a: i32[], i: i32, j: i32): i32 {
    const left = &a[i]
    const right = &a[j]
    const saved = raw left[0]
    raw left[0] = raw right[0]
    raw right[0] = saved
    return a.push(42)
}
const values: i32[] = [7, 11]
print(swap(values, 0, 1), values) // 3 [11, 7, 42]
```

`&a[i]` 在声明时只计算一次 `i` 并检查边界。`[0]` 表示所借的那个元素，不是原数组的第 0 项。上例若改为 `swap(values, 0, 0)`，第二个借用会在交换之前报 `borrow conflict`。最后一次使用后，数组可再次扩容。执行、检查和严格编译都会检查借用，无需 `--check-safety`。`jx check` 不执行程序，因而不能排除取决于实参的动态冲突。

- 块或普通函数内可用 `const p = &x` 或 `let p = &x`，不写指针类型。`x` 必须是同一分析体内已声明的标量变量或普通形参；动态值须实际为整数、浮点数、布尔或字符串。`const x` 只可读；`const p` 不禁止修改可写目标。
- 未标注类型的可写标量可通过 `raw p[0]` 换成另一种标量。写入 `null`、数组或对象会失败，原值保持不变。参见[四种运行方式的示例](selfhost.md#动态标量与解构)。
- 多个只读借用可以共存。编译器依据是否存在 `raw p[0] = ...`、复合赋值或自增自减来判定独占写借用，从声明开始禁止其他读写。`raw` 只标记此次访问，不取消借用、边界、类型或溢出检查。原有二元 `&`、`&=` 和名为 `raw` 的普通变量、函数仍可用。
- `&a[i]` 要求明确的 `i32[]` 或 `[i32; N]` 绑定、可追踪的常量别名及 `i32` 下标。`const` 数组绑定不冻结元素。不同元素允许同时写，同一数组在借用期间不得 `push`、`pop`，也不能重绑借用来源。检查也覆盖经其他受支持数组绑定的访问。
- 自动结束借用不等于释放底层存储。分析考虑分支、循环回边和提前返回，通常以语句为单位；新借用的下标求值与准入、普通赋值的读与最终写可分别判断。复杂表达式可拆为独立语句。无法证明调用效果、找不到原始绑定或无法追踪的聚合访问会被保守拒绝。
- 借用本身不能重绑、复制或放入容器。只有下文列出的函数形式支持借用参数和返回借用；可以返回 `raw p[0]` 读出的标量。暂不支持顶层借用声明、类内借用、参数默认值中的借用和 `for` 头部的借用声明。REPL 中将目标和借用放在同一个块或函数里。

这不是通用 `ptr<T>`、裸地址、指针运算或跨任务借用；没有 `raw { ... }`、C 调用、`pin` 或手写生命周期。`--explain` 展示的是转换后的普通绑定读取与容器关系，而非指针释放时间。

### 数组区间借用

```jx
{
    const a: i32[] = [10, 20, 30, 40]
    const left = &a[0..2]
    const right = &a[2..4]
    for i in 0..left.length {
        raw right[i] += raw left[i]
    }
    print(a) // [10, 20, 40, 60]
}
```

- `&a[lo..hi]` 借用原数组的半开区间，含 `lo`、不含 `hi`，不复制元素。两个端点都要写，按从左到右的顺序各求值一次。创建时检查 `0 <= lo <= hi <= a.length`，即使之后没用到也检查。端点和相对下标要求 `i32`。
- `p.length` 是 `hi - lo`。`raw p[i]` 先验证 `0 <= i < p.length`，再访问 `a[lo + i]`。空区间合法，长度为零，不能读写任何元素。普通元素、标量和字段借用仍只接受 `raw p[0]`。
- 两个只读区间可以重叠；有一方可写时，**整个所借区间**都需要独占。将上例改成 `&a[1..3]` 就会冲突，即使实际只写了 `raw right[1]`。检查也覆盖单元素借用、普通下标读写和数组别名。相邻区间不冲突。
- 查看长度也算使用；最后一次使用前禁止重绑来源或通过别名 `push`、`pop`，空区间也一样。区间不是可复制的数组值，不能保存、再借用或传给未经检查的函数。`a[lo..hi]` 不是普通切片语法。见[区间交换](../examples/ranges.jx)和[双区轮换](../examples/bench/ranges.jx)。

编译器会自动省去能证明多余的检查。例如 `for i in 0..left.length` 中，只要 `i` 没被改写，`raw left[i]` 就不需要每轮再检查相对下标。上例中两个区间都长 2，所以 `raw right[i]` 也安全。如果右边更短，仍会检查右边的下标。对 `&a[0..n]` 和 `&a[n..end]`，只要能证明两处 `n` 是同一个不变的 `i32` 值，也不用在运行时比较区间是否重叠。这些优化不关闭普通数组边界检查，也不会跳过端点计算中的错误。

### 借用参数、返回与字段

```jx
struct Pair { x: i32, y: i32 }
fn horizontal(a: Pair) => &a.x
fn add(p, n: i32) { raw p[0] += n }
fn sum(p, q) => raw p[0] + raw q[0]

{
    const a = Pair { x: 3, y: 4 }
    const x = horizontal(a)
    const y = &a.y
    add(x, 5)
    print(sum(x, y)) // 12
    add(&a.y, 2)
    print(a.x, a.y) // 8 6
}
```

`horizontal(a)` 返回的是调用者对象的 `x` 字段借用，不是 `horizontal` 内的临时变量。`add` 写回原字段；即使 `x` 声明为 `const`，它指向的字段也可以写。把 `&a.y` 改为 `&a.x` 会与 `x` 的独占写冲突。不同实例的同名字段互不影响，不能静态判断时比较实际对象身份。

- **形参**：从 `raw p[0]` 推断借用，不加指针或生命周期标注。支持私有或导出的普通函数，最多 64 个必选普通形参，无默认值和解构。读取函数体是一条返回表达式，写入函数体是一条对借用目标的赋值或更新，只作独立语句调用。表达式仅使用形参、字面量、算术、比较、位运算或条件选择等，不能调用其他函数、访问全局或保留借用。可传多个读借用和至多一个写目标，不能把同一借用同时当作读、写两个实参。支持命名实参；通常先声明借用再传入。独立调用还可将第一个位置实参写成 `&x`、`&a[i]`、`&a[lo..hi]` 或 `&a.x`。把区间传给使用 `raw p[0]` 的助手时，访问的是区间首元素。
- **返回**：`fn at(a: i32[], i: i32) => &a[i]`、`fn first(a) => &a[0]` 和示例中的 `horizontal` 均可使用。还可直接返回第一个形参的区间，如 `fn window(a: i32[], lo: i32, hi: i32) => &a[lo..hi]` 或 `fn prefix(a, n) => &a[0..n]`。下标和端点只能是整数字面量或其余形参；形参须按声明顺序各用一次。调用时使用位置参数，首参必须是可追踪的绑定，结果直接初始化局部借用，例如 `const p = at(items, i)`。显式标注的来源类型须与调用处已知类型一致；显式 `i32` 下标按普通形参规则转换。不能返回 `&局部变量`、`&形参槽`、任意动态选择的地址或把借用传给未知函数。
- **字段**：仅具名 `struct` 的 `i32` 字段。支持已知类型的绑定和可追踪的结构体字面量。暂不含类、动态对象或任意层字段路径。

### 跨模块借用

将下面的两个文件放在同一目录，然后运行 `jx main.jx`，或用 `jx build main.jx --aot=strict -o app` 编译。

```jx
// ops.jx
export struct Counter { count: i32 }
export fn value(c: Counter) => &c.count
export fn add(p, n: i32) { raw p[0] += n }
```

```jx
// main.jx
import { Counter as Meter, value, add as increase } from './ops'
{
    const meter = Meter { count: 40 }
    const p = value(meter)
    increase(p, 2)
    print(meter.count) // 42
}
```

- `value` 的返回来源是 `meter.count`。把 `print` 移到 `increase` 之前会触发独占写冲突，即使调用文件中没有 `&` 或 `raw`。只导入返回借用的助手也会照常初始化依赖模块，`jx check` 则不执行初始化。
- `Meter` 仍是 `ops.jx` 定义的 `Counter`。同一类型用两个名字导入时，仍可能指向同一个对象；从其他文件导入的同名同字段结构体不能冒充它。
- 导出的是助手而非借用值。必须直接调用，不能复制助手、把借用存入模块变量或从普通函数再转交借用。助手内仍禁止嵌套调用、读写全局和保留借用；不支持在形参默认值或类内调用。
- REPL 成功导入的助手可以在下一次输入中使用；失败的导入不占用名字。借用本身仍须在同一个局部块或函数内使用。完整示例见[发货助手](../examples/bench/dispatch/slots.jx)和[调用文件](../examples/bench/dispatch/main.jx)。

### 格式化、纠错与类型展示

```sh
jx fmt main.jx
jx fmt main.jx --types
jx fmt main.jx --all
jx fmt main.jx --fix --migrate --interactive --write
```

一次处理一个 `.jx` 文件。默认只预览，按原文件行号和该行第一个差异的列号（从 1 起，按 Unicode 标量计数）报告原因。`-` 是原文，`+` 是新内容；引号和转义用于显示制表符等不可见字符，不会作为外层引号写入文件。

| 选项 | 行为 |
| --- | --- |
| 无 | 用四个空格缩进，整理符号间距，省略可安全删除的末尾分号。保留原换行、注释内容、字符串、数值和模板原文，模板内的插值代码也不改。 |
| `--fix` | 额外清理解析器忽略的空语句，如 `let n=1;;` 中重复的分号。不猜测缺失的表达式、类型或变量名。 |
| `--migrate` | 额外将函数声明 `function` 缩写为 `fn`，将旧运算符 `===` / `!==` 迁移为 `==` / `!=`，包括模板的插值表达式，不改动注释和字面文本。`struct` 改成 `class` 会增加构造入口，只给建议。迁移以 JX 语义为准，不保证改后仍可用 Node.js 运行。 |
| `--types` | 单独使用只显示严格 AOT 的推断结果。读取依赖，只报告入口文件内可推断的函数、方法和顶层绑定。同一函数可能有多条特化结果，`[for x: B]` 表示只针对该输入。既不执行程序，也不调用 `rustc` 或插入类型标注。超出严格 AOT 能力时显示 `types unavailable`，不阻止其他排版操作。 |
| `--all` | 合并排版、`--fix`、`--migrate` 和 `--types`；仍只预览。 |
| `--interactive` | 按变更行选择：`y` 接受，`n` 或回车跳过，`a` 接受当前及剩余行，`q` 或输入结束取消整次操作。没有 `--write` 仍不写入。 |
| `--write` | 复核候选源码后一次写回；不会逐行覆盖，也不会改动导入的文件。 |

例如 `function add(a,b){return a+b;}` 经 `--migrate` 得到 `fn add(a, b) { return a + b }`。若同时调用 `add(1, 2)` 和 `add('J', 'X')`，`--types` 分别展示整数和字符串签名，而不会把 `add` 固定成某一个类型。

`for (;;)`、空循环体和可能改变跨行解析的分号会保留。不会把 `return` 与下一行强行拼接。解析失败、确认期间原文改变、不能保留访问权限或替换失败时不覆盖原文件。写回依赖 Linux `/proc/self/fd`，仅支持单硬链接、可写、无特殊权限位的普通文件；拒绝符号链接、所有者或属组会改变的替换，以及检测到 ACL 或扩展属性的文件。使用同目录临时文件和原子重命名；请勿与其他写入者同时编辑同一文件。

### 用 JX 格式化文件（开发版）

在仓库根目录运行 `jx run compiler/fmt.jx -- input.jx` 预览完整源码。用 `--check` 检查，`--out new.jx` 另存，`--write` 写回。详见 [JX 格式化工具](jx-formatter.md)。

### jx-lsp

新版安装脚本在 `jx` 旁安装相对链接 `jx-lsp`。手动解压时请保留这两个文件的相对位置。运行 `jx-lsp --version` 可以检查版本。

从不带语言服务的旧版本升级后，可再运行一次新版 `jx update` 补装链接。`--check` 不写文件。遇到已有同名程序会保留它，此时可用 `jx lsp --stdio`。

在编辑器中关联扩展名 `.jx`、语言 ID `jx` 和命令数组 `["jx-lsp", "--stdio"]`。服务由编辑器按需启动。安装脚本不改编辑器设置。

| 编辑时 | 服务返回 |
| --- | --- |
| 输入代码 | 候选包含关键字、原始类型、顶层声明、导入名、常见函数参数和块内局部变量。编辑器根据输入筛选。 |
| 请求行内补全 | `textDocument/inlineCompletion` 预测光标到行尾的内容，仅在光标后没有其他代码时返回。依据是前文的相同语句、作用域内的名字、常见语句形式和未闭合的括号，不联网。 |
| 输入 `JSON.` | 提示 `parse`、`has`、`stringify`。 |
| 输入 `user.` | 根据对象字面量、类构造、类型标注或简单别名提示字段和方法。动态计算的属性、复杂泛型和继承链可能无法推断。 |
| 输入 `v.`，`v` 为 `Vector<i32>()` 等集合 | 列出该集合的公开方法，附参数和返回类型。 |
| 输入 `clamp(15, ` | `textDocument/signatureHelp` 返回函数的参数、说明和当前参数。支持嵌套调用、导入别名、类、方法和命名参数。 |
| 输入未导入的标准库名字 | 候选排在本地名字之后，选中后自动加入 `import`。已从该模块导入时合并到同一列表。本地已有同名定义时不列出。 |
| 输入 `from "` | 列出标准模块名，选中后替换整个路径。 |
| 悬停 | 查看声明和紧邻其上方的 `//` 或 `///` 注释。标准库函数显示参数、返回值、说明和示例。 |
| 跳转定义、查找引用 | 区分同名变量和导入别名。查找范围为已打开文件及其已解析的本地 JX 依赖。 |
| 重命名 | 返回编辑清单，由客户端应用。支持普通变量、参数、函数、类型、显式导入别名。保留对象简写的原键名。 |
| 编辑 `import { } from "std.math"` | 在花括号内请求补全，列出该标准模块的导出名。候选附有参数和说明，已导入的名字也一样。 |
| 查看源码 | 用语义标记区分关键字、类型、函数、变量、属性、字符串、数字、注释和运算符。颜色由编辑器主题决定。 |
| 打开文档大纲 | 列出本文件顶层的函数、类型、变量和常量。 |
| 修改文件 | 对本地 `.jx` 缓冲区使用 `jx check` 的检查流程。优先读取已打开的导入文件，报告首个错误，不执行程序。无本地路径时只检查语法。未改动的依赖模块（文本及其全部导入都未变，包括磁盘上的文件）复用上次的解析、安全分析和编译准备。被编辑文件中自身及可能调用的函数都未变的函数，也复用上次的安全分析。结果与重新检查完全相同。 |
| 写错名称或参数个数 | 没有错误时，对当前文件给出与 `jx check` [相同的警告](#写错的名称和参数个数)，标出整个名称。导入的文件在各自打开时检查。 |
| 请求快速修复 | `textDocument/codeAction` 将写错的名称改为相近的名字，需要时加入 `import`。每条警告最多三个建议，没有相近的名字时不提供。 |
| 格式化文档 | 以 `jx fmt` 默认规则计算编辑，校验通过后交由编辑器应用。服务不写回源码。 |

重命名导出名称会修改范围内的导入处，保留显式别名。重命名别名只影响本地。服务会拒绝非法名称和已检测到的冲突。
重命名前请打开其他依赖此模块的文件，并检查预览。服务不会扫描整个目录。属性、方法和复杂解构不支持可靠的重命名。

目前使用全文同步和 UTF-16 位置。单条输入消息上限为 16 MiB。补全和高亮基于词法单元及其上下文，尚无项目级类型推断。

以下配置适用于 [Neovim 0.11 的内置 LSP 客户端](https://neovim.io/doc/user/lsp/)。将它加入 `init.lua`，重新打开 `.jx` 文件。输入字母或点号可触发补全，也可按 `Ctrl-Space` 手动请求。

```lua
vim.filetype.add({ extension = { jx = "jx" } })
vim.lsp.config("jx", {
  cmd = { "jx-lsp", "--stdio" },
  filetypes = { "jx" },
  on_attach = function(client, buf)
    local triggers = { ".", '"', "'" }
    for ch in ("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ_"):gmatch(".") do
      table.insert(triggers, ch)
    end
    client.server_capabilities.completionProvider.triggerCharacters = triggers
    vim.lsp.completion.enable(true, client.id, buf, { autotrigger = true })
    vim.keymap.set("i", "<C-Space>", vim.lsp.completion.get, { buffer = buf })
    vim.keymap.set("n", "K", vim.lsp.buf.hover, { buffer = buf })
    vim.keymap.set("n", "gd", vim.lsp.buf.definition, { buffer = buf })
    vim.keymap.set("n", "grr", vim.lsp.buf.references, { buffer = buf })
    vim.keymap.set("n", "grn", vim.lsp.buf.rename, { buffer = buf })
  end,
})
vim.lsp.enable("jx")
```

### Bash 自动补全

在当前 Bash 会话中运行 `source <(jx completions bash)`，然后按 `Tab` 补全子命令、选项和 `.jx` 文件路径。安装脚本会尝试将补全文件写到 `${XDG_DATA_HOME:-$HOME/.local/share}/bash-completion/completions/jx`；已启用 `bash-completion` 的 Bash 可按需加载该文件。

`jx update` 成功升级后使用新版脚本刷新同一路径，已是最新版时也会补装或刷新。已有文件内容一致时不重写；符号链接及没有 JX 生成标头的自定义文件会保留。补全更新失败不回滚程序，也不会修改 `.bashrc`。`jx update --check` 不修改补全。用不支持刷新补全的旧程序升级后，可再运行一次 `jx update`。当前 Bash 若已缓存旧脚本，请重新执行上面的 `source` 命令。

### 自更新

自更新适用于手动安装的 Linux x86-64 版。检查需要 `curl`；实际更新还需要 `sha256sum` 和安装目录写权限。更新经 HTTPS 获取官方 `SHA256SUMS`，按清单中的版本下载程序，通过 SHA256、ELF 架构和 `--version` 校验后才原子替换可执行文件。失败不会替换原程序，入口软链接也保持不变。校验和与程序来自同一发布源，不是独立签名。包管理器安装的 JX 请走原渠道；v0.1.0 不支持自更新，须先手动升级。

### 导出 C11

`--backend=c` 把程序导出为一个独立的 C11 源文件，只依赖 C 标准库和 `libm`。导出时不调用 C 编译器，也不覆盖已有文件。

```sh
jx build examples/scalar.jx --backend=c -o scalar.c
cc -std=c11 -O2 scalar.c -lm -o scalar && ./scalar
```

| 范围 | 说明 |
| --- | --- |
| 支持 | 整数、`f64`、`bool`、字符串、各层数组、[结构体与类](#在导出的代码中使用结构体与类)、闭包、模块、函数和尾调用，以及 `setExitCode` |
| 数学函数 | `std.math` 的取整、开方、比较类函数 |
| 不支持 | 动态对象与动态值、异常、`defer`、JSON、任务、文件、正则和三角等函数。用到时在导出前报错并指出位置 |
| 结果 | 输出、退出码、错误信息和位置与 VM 一致，包括整数溢出、数组越界和 1,024 层调用上限 |

`[[1, 2], [3]]` 这类各行长度不同的字面量会按动态值处理，请先声明类型，如 `let rows: i32[][] = [[1, 2], [3]]`。

#### 在导出的代码中使用结构体与类

导出函数可以在内部使用结构体和类，也可以把它们保存在模块变量中，供以后的调用使用：

```jx
struct Item { name: string, weight: f64 }
let items: Item[] = []

export fn add(name: string, weight: f64): i32 {
  items.push(Item { name, weight })
  return items.length
}
export fn total(): f64 {
  let sum = 0.0
  for item in items { sum += item.weight }
  return sum
}
```

| 约定 | 说明 |
| --- | --- |
| 行为 | 共享引用、`==` 比较身份、打印格式和循环引用报错都与 VM 一致 |
| 字段类型 | 数值、`bool`、字符串、结构体、类、接口，以及它们的数组 |
| 跨 C 边界 | 结构体、类和接口的值不能作为导出函数的参数或返回值。这类函数会跳过，原因列在头文件末尾 |
| 类 | 支持继承、重写、`super`、接口、组合、泛型类和闭包，按实例的实际类型选择方法 |
| 方法的返回类型 | 与默认后端相同：通过父类类型调用的方法不能返回类，可以改为返回接口 |

从 C 调用 JX 函数时，用 `--header` 生成声明，并以 `-DJX_NO_MAIN` 编译：

```jx
export fn affine(x: f64): f64 => 2.0 * x + 1.0
```

```sh
jx build affine.jx --backend=c --header=affine.h -o affine.c
cc -std=c11 -O2 -DJX_NO_MAIN affine.c host.c -lm -o host
```

| 约定 | 说明 |
| --- | --- |
| 名称 | `affine` 在 C 中为 `jx_affine`。不能从 C 调用的导出项列在头文件末尾并说明原因 |
| 类型 | 形参和返回值可以是数值、布尔、字符串，以及它们的一维数组。不支持嵌套数组和剩余参数。[默认参数](#从-c-省略默认参数)可以省略 |
| 初始化 | 首次调用时自动执行一次模块顶层代码，也可提前调用 `jxrt_init()` |
| 错误 | JX 运行时错误默认写入标准错误，并以状态 1 结束整个进程。也可以[返回给调用方](#返回错误) |
| 线程 | 生成的代码使用全局状态，不能从多个线程同时调用 |
| 编译选项 | 请用 `-std=c11`，不要用 `-ffast-math`。会改变浮点结果的常见选项在编译时报错 |

字符串和数组按“指针加长度”传递：

```jx
export fn greet(name: string): string => "你好 " + name
export fn scale(xs: f64[], by: f64): f64[] {
  for i in 0..xs.length { xs[i] = xs[i] * by }
  return xs
}
```

```c
size_t n;
char *text = jx_greet("JX", 2, &n);           /* n 为字节数 */
double in[] = {1.0, 2.0};
double *out = jx_scale(in, 2, 0.5, &n);       /* n 为元素个数，in 不变 */
jxrt_free(text);
jxrt_free(out);
```

| 约定 | 说明 |
| --- | --- |
| 参数 | 每个字符串或数组后面跟一个 `size_t` 长度：字符串为 UTF-8 字节数，数组为元素个数。长度为 0 时指针可以是 `NULL` |
| 复制 | JX 使用参数的副本，函数内的修改不影响调用方。需要修改结果时请返回数组 |
| 返回值 | 末尾的 `size_t *result_len` 接收长度，不需要时传 `NULL`。只有出错时才返回 `NULL`。字符串末尾另有一个零字节 |
| 释放 | 每个返回的字符串或数组都要用**同一个库**的 `jxrt_free` 释放，不要用 `free` |
| 检查 | 字符串不是有效 UTF-8、指针为空但长度不为 0、长度过大或与定长数组不符时，在函数执行前报错。指针和长度是否匹配由调用方保证 |

#### 字符串数组

`string[]` 参数是一个指针数组，后面跟每个字符串的字节数和元素个数：

```jx
export fn mark(names: string[], suffix: string = "!"): string[] {
  for i in 0..names.length { names[i] = names[i] + suffix }
  return names
}
```

```c
const char *in[] = {"甲", "乙"};
size_t *lens, n;
const char **out = jx_mark(in, NULL, 2, "?", 1, &lens, &n);
for (size_t i = 0; i < n; i++) printf("%s %zu\n", out[i], lens[i]);  /* 甲? 4，乙? 4 */
jxrt_free(out);                                /* 同时释放所有字符串和 lens */
```

| 约定 | 说明 |
| --- | --- |
| 参数长度 | `a0_lens` 是各字符串的字节数。传 `NULL` 表示每个字符串都以零字节结尾 |
| 返回值 | 指针、长度和内容在同一块内存中，只需对返回的指针调用一次 `jxrt_free`，不要单独释放其中的字符串或长度 |
| 再次传入 | 返回的数组和长度可以直接作为另一个 JX 函数的参数，不需要转换类型。字符串内容只读 |
| 返回长度 | `result_lens` 接收各字符串的字节数，`result_len` 接收元素个数，不需要时传 `NULL`。出错时分别为 `NULL` 和 0 |
| 检查 | 任一字符串无效时，在函数执行前报错并指出从 0 开始的下标，如 `mark: argument 1 at index 1 is not valid UTF-8` |

#### 从 C 省略默认参数

C 没有默认参数，因此每种省略方式各有一个函数，名称末尾是传入的 JX 参数个数。上例的 `mark` 还会生成 `jx_mark_1`：

```c
const char **out = jx_mark_1(in, NULL, 2, &lens, &n);  /* suffix 为 "!" */
```

| 约定 | 说明 |
| --- | --- |
| 默认值 | 每次调用时由 JX 计算，可以引用前面的参数和模块变量，结果与在 JX 中调用相同 |
| 范围 | 只能省略末尾的参数。`jx_mark` 仍需要全部参数 |
| 重名 | 如果同时导出了可从 C 调用的 `mark_1`，`jx_mark_1` 指向它，头文件末尾会列出缺少的省略形式 |

#### 返回错误

默认情况下，JX 运行时错误会结束整个进程。加载后调用一次 `jxrt_return_errors()`，出错的函数就会返回调用方，进程继续运行：

```c
jxrt_return_errors();
double y = jx_affine(3.0);
const char *error = jxrt_error();              /* 成功时为 NULL */
if (error) fprintf(stderr, "%s\n", error);     /* 如 main.jx:3:7: index out of bounds */
```

| 约定 | 说明 |
| --- | --- |
| 检查 | 每次调用后都要查看 `jxrt_error()`。只看返回值不够，因为 0 也可能是正常结果 |
| 返回值 | 出错时数值为 0，布尔为 `false`，字符串和数组为 `NULL`，`*result_len` 为 0 |
| 错误文本 | 与默认打印的内容相同，末尾没有换行。下次调用 JX 函数前有效，不要释放 |
| 已有改动 | 出错前对模块变量的修改和已打印的输出会保留。其余内存自动释放，之后可以继续调用 |
| 初始化失败 | 模块顶层代码只执行一次。如果它出错，之后每次调用都返回同一个错误 |
| 生效范围 | 只影响当前库，不能关闭。同时使用多个 JX 库时，请用 `dlopen` 或 `ctypes` 分别取得各库的这两个函数 |

已在 Linux x86-64 上用 GCC 验证，其他编译器和平台尚未测试。

### 生成动态库

`--emit=shared` 把入口模块的 `export fn` 编译成动态库。它先导出 C11，再调用 C 编译器，因此支持范围、命名、初始化、错误和线程约定都与[导出 C11](#导出-c11)相同。

```sh
jx build affine.jx --emit=shared --header=affine.h -o libaffine.so
jx build affine.jx --emit=shared --target=x86_64-windows -o affine.dll
```

用 Python 调用：

```python
import ctypes
lib = ctypes.CDLL("./libaffine.so")
lib.jx_affine.argtypes, lib.jx_affine.restype = [ctypes.c_double], ctypes.c_double
print(lib.jx_affine(3.0))  # 7.0
```

返回字符串或数组时，`restype` 请用 `c_void_p` 或数值指针。用 `c_char_p` 会丢失指针，无法释放：

```python
n = ctypes.c_size_t()
lib.jx_greet.argtypes = [ctypes.c_char_p, ctypes.c_size_t, ctypes.POINTER(ctypes.c_size_t)]
lib.jx_greet.restype = ctypes.c_void_p
lib.jxrt_free.argtypes, lib.jxrt_free.restype = [ctypes.c_void_p], None
name = "JX".encode()
text = lib.jx_greet(name, len(name), n)
print(ctypes.string_at(text, n.value).decode())  # 你好 JX
lib.jxrt_free(text)
```

传入和取回 `string[]`，并省略默认参数：

```python
sizes = ctypes.POINTER(ctypes.c_size_t)
lib.jx_mark_1.argtypes = [ctypes.POINTER(ctypes.c_char_p), sizes, ctypes.c_size_t,
                          ctypes.POINTER(sizes), sizes]
lib.jx_mark_1.restype = ctypes.POINTER(ctypes.c_void_p)
names = [name.encode() for name in ("甲", "乙")]
lens = sizes()
out = lib.jx_mark_1((ctypes.c_char_p * len(names))(*names), None, len(names), lens, n)
print([ctypes.string_at(out[i], lens[i]).decode() for i in range(n.value)])  # ['甲!', '乙!']
lib.jxrt_free(out)
```

把 JX 错误转换成 Python 异常：

```python
lib.jxrt_error.restype = ctypes.c_char_p
lib.jxrt_return_errors()

def call(function, *args):
    result = function(*args)
    error = lib.jxrt_error()
    if error is not None:
        raise RuntimeError(error.decode())
    return result

print(call(lib.jx_affine, 3.0))  # 7.0
```

| 约定 | 说明 |
| --- | --- |
| 编译器 | `.so` 需要 `cc`，`.dll` 需要 MinGW-w64 的 `x86_64-w64-mingw32-gcc`。Debian 可安装 `gcc-mingw-w64-x86-64` |
| 导出 | 只导出 `jx_` 开头的函数、`jxrt_return_errors`、`jxrt_error`，以及需要时的 `jxrt_free`。没有可用的导出函数时报错 |
| 初始化 | 第一次调用时执行模块顶层代码，没有 `jxrt_init()`。多个 JX 库可以同时加载，状态各自独立 |
| 错误 | JX 运行时错误默认会结束加载它的**整个进程**。长期运行的程序请先调用 `jxrt_return_errors()`，见[返回错误](#返回错误) |
| Windows | 依赖系统的 `KERNEL32.dll` 和 `msvcrt.dll`。用 `LoadLibrary` 或 `ctypes` 加载，MinGW 可直接链接 |

## 2. REPL

终端中 `> ` 提示输入新语句，`... ` 表示正在等待多行输入补全。提交后，顶层表达式会自动显示结果；声明和赋值不会自动显示。变量和函数可以在后续输入中使用，出错不会清空已有绑定。运行时错误不会撤销已发生的输出和普通赋值。包含 `import` 的输入失败时，不会留下这次输入新声明或导入的名字；已成功初始化的依赖仍保留在会话缓存中。

```text
> let n: i32 = 21
> function twice(x: i32): i32 {
...     return x * 2;
... }
> twice(n)
42
> .exit
```

| 按键或输入 | 交互终端中的行为 |
| --- | --- |
| 左、右方向键；`Home` / `End` | 移动行内光标，或跳到行首、行尾。支持在行内插入和删除 UTF-8 字符（包括中文）。 |
| 上、下方向键 | 逐条浏览本次会话已提交的输入；回到最新位置时恢复未提交的草稿。 |
| `PageUp` / `PageDown` | 在输入提示行按屏浏览历史；在帮助或长输出的分页界面中前后翻页。 |
| `Tab` | 补全光标前的名字：关键字、本次会话定义的名字、`.` 之后的成员，`std` 导入列表中的导出名，以及 `from "` 之后的标准模块名。唯一候选或公共前缀直接插入；再按一次列出全部候选。光标前只有空白时插入缩进。 |
| 输入时的提示 | 提示行下方按最近使用的顺序列出匹配的名字。在函数调用中先显示参数，再列出名字。光标在行尾且启用颜色时，灰色文字是预测的后续内容，按右方向键接受，继续输入则忽略。预测只根据历史输入和本次会话离线生成。 |
| `?` / `.help` | 在 `> ` 提示行单独输入并回车，打开帮助目录。`.help syntax`、`.help std`、`.help repl`、`.help keys` 分主题显示，`.help all` 显示完整帮助。分页界面中空格向下翻一页，上、下方向键逐行滚动，`q` 返回提示行。 |
| `.help 名字` | 显示一个关键字、本次会话中定义的名字或标准库函数。标准库函数列出参数、返回值、说明和可以直接运行的示例。 |
| `.help std.math` | 列出一个标准模块的全部函数及其参数。 |
| `.exit` | 在新提示行单独输入并回车，退出 REPL；输入结束（EOF，通常可在空行按 `Ctrl+D`）也可退出。 |

输入时按 `jx-lsp` 的规则着色关键字、类型、函数、字符串、数字和注释，错误信息显示为红色，结果保持原样。设置环境变量 `NO_COLOR`（非空）可关闭颜色。光标位于函数调用的括号内时，提示行下方显示被调函数的参数：当前参数写在 `[ ]` 中，后面是一句说明。会话中的函数、类和方法、标准库函数、集合的方法都有提示。

在终端中写错函数、变量、标准模块或导出名时，错误下一行给出最多 3 个建议，需要时附导入语句。例如输入 `sqr(2.0)`：

```text
<repl>:1:1: unknown function 'sqr'
  Did you mean sqrt?  import { sqrt } from "std.math"
```

重定向输入时没有交互行编辑、补全、着色、参数提示和拼写建议，重定向输出时不分页。

## 3. 源码、表达式和类型

- 源文件使用 UTF-8。标识符首字符可以是 Unicode 字母（如 `分数`）、`_` 或 `$`，后续还可使用 Unicode 数字。关键字不能作标识符。
- 用 `//` 写行注释、`/* … */` 写块注释。简单语句独占一行时通常不写 `;`，也可以显式写出。同行相邻的简单语句、传统 `for` 头部的两个分隔位置仍需要分号。换行不一定结束表达式，例如下一行的 `[` 可能继续上一行的索引；若要另起一条数组解构赋值，请在前一条表达式之后保留 `;`。
- `let 名称 = 表达式` 声明可重赋值的绑定，`const 名称 = 表达式` 声明不可重赋值的绑定；两者都必须初始化。声明有块级作用域，同一作用域内不能重复声明。`const` 不阻止修改所引用数组的元素。
- `=`、`+=`、`-=`、`*=`、`/=`、`%=` 和位运算复合赋值用于赋值语句（目标须是变量、可写数组索引或可写字段），不是可嵌入其他表达式的运算符。数值目标可用后缀 `i++`、`i--`，仅作独立语句或 `for` 步进。目标只求值一次，后缀不能另起一行；不支持 `++i` 或 `let old = i++;`。
- 运算符从高到低依次为：调用、索引和成员访问；一元 `-`、`!`、`~`；`*`、`/`、`%`；`+`、`-`；`<<`、`>>`、`>>>`；`<`、`<=`、`>`、`>=`；`==`、`!=`；`&`；`^`；`|`；`&&`；`||`；`??`；`条件 ? 真值分支 : 假值分支`。可用括号分组。三元表达式只求值选中的分支。相等运算只做严格比较，`1 == "1"` 为假。
- `print(a, b)` 和 `console.log(a, b)` 都是输出语句，参数显示值以空格隔开，末尾换行；不能当作表达式使用。

### 可选链和空值合并

`?.` 在接收者为 `null` 时结束当前连续访问链，结果是 `null`。`??` 先计算左侧，仅当结果为 `null` 时才计算右侧。每个执行到的表达式只求值一次。

```jx
const row = JSON.parse('{"user":null,"scores":[0],"active":false}')
print(row?.user?.name ?? "guest") // guest
print(row?.scores?.[0] ?? 10)     // 0
print(row?.active ?? true)        // false
```

| 写法 | 求值规则 |
| --- | --- |
| `a?.b.c` | 若 `a` 为 `null`，跳过 `.b.c`。若只有 `a.b` 为 `null`，普通的 `.c` 仍会执行 |
| `a?.b?.c` | 分别检查 `a` 和 `a.b`。括号会结束当前链，所以 `(a?.b).c` 总会尝试读取 `c` |
| `xs?.[index()]` | 若 `xs` 为 `null`，跳过 `index()`。若数组存在，越界仍会报错 |
| `obj?.method(arg())` | 若 `obj` 为 `null`，跳过实参和方法调用。接收者存在时仍按普通方法调用处理 |
| `a ?? b ?? c` | 从左到右取第一个非 `null` 值。`false`、`0` 和空字符串都会保留 |
| `flag ?? true ? a : b` | 等价于 `(flag ?? true) ? a : b`，条件仍须是布尔值 |

可选链不能直接作为赋值或自增目标。当前支持属性、索引和方法调用，暂不支持 `fnValue?.()`。

`?.` 只跳过空接收者，`??` 不捕获异常。默认 ELF 仍会拒绝 `0?.foo` 这类静态类型无效的访问。需要区分 JSON 缺失属性与显式 `null` 时用 `JSON.has`。

[运行示例](../examples/nullish.jx)适用于 VM、默认 Linux x86-64 ELF、自举字节码和自举 ELF。Rust 参考后端暂不支持这两个运算符。

### 逻辑短路和空值合并赋值

`&&` 和 `||` 从左向右求值。每个实际用到的操作数都必须是 `bool`，结果也是 `bool`。`&&` 优先于 `||`，两者都优先于 `??`。位运算 `&` 和 `|` 仍要求整数。

```jx
const options = { enabled: true, retries: 0 }
options.retries ??= 3
options.timeout ??= 30
print(options.retries, options.timeout) // 0 30
print(options.enabled && (options.retries > 0 || options.timeout > 0)) // true
```

| 写法 | 何时计算右侧 |
| --- | --- |
| `ready && send()` | 仅当 `ready` 为 `true` |
| `cached \|\| load()` | 仅当 `cached` 为 `false` |
| `ready &&= send()` | 仅当 `ready` 为 `true` 时，调用 `send()` 并写回布尔结果 |
| `cached \|\|= load()` | 仅当 `cached` 为 `false` 时，调用 `load()` 并写回布尔结果 |
| `name ??= lookup()` | 仅当可写变量 `name` 的当前值为 `null` |
| `config.port ??= 80` | 属性缺失或值为 `null` 时才写入，保留 `0`、`false` 和空字符串 |
| `items[key()] ??= make()` | 先求值接收者和下标，各一次。读取的值为 `null` 时才执行 `make()` |

`&&=`、`||=`、`??=` 都是赋值语句。前两种要求左侧和实际执行的右侧均为布尔值。接收者和下标只计算一次。

数组越界时会先报错，不会计算右侧或自动扩容。右侧抛错时不会执行最后的写入，先前发生的副作用仍然保留。可选链不能用作赋值目标。

[可运行示例](../examples/logic.jx)会输出一次 `loading defaults`。VM、默认 Linux x86-64 ELF、自举字节码和自举 ELF 支持上述写法。

### 可空标量

`?i32`、`?i64`、`?f64`、`?bool` 和 `?string` 可以标注变量、函数参数和返回值。`null` 以外的值仍须满足对应标量的类型约束。当前不支持可空数组、数组中的可空类型注解或可空记录字段。

```jx
fn next(x: ?i32): ?i32 {
    if x == null { return null }
    return x + 1
}

fn hasText(s: ?string): bool => s != null && s.length > 0

print(next(null), next(41))     // null 42
print(hasText(null), hasText("JX"))  // false true
```

| 写法 | 判空结果的作用范围 |
| --- | --- |
| `if x != null { print(x + 1) }` | 在条件成立的分支内，`x` 可按整数使用 |
| `if x == null { return 0 }` | 空值分支已经返回，后面的语句可直接使用 `x` |
| `s != null && s.length > 0` | 右侧只在 `s` 非空时执行 |
| `flag == null \|\| !flag` | 右侧只在 `flag` 非空时执行 |
| `x ?? 0` | 给表达式提供默认值，`x` 本身不变 |
| `x ??= 0` | 若 `x` 为空则写入 `0`，后续可直接用 `x` 做计算 |

未经判空就写 `x + 1`、`!flag` 或 `s.length`，`jx check` 会报告编译错误。重新赋给 `x` 一个可能为空的值会使原判定失效。内层同名变量需要独立判空。

运行 `jx run examples/nullable.jx` 可查看[基础示例](../examples/nullable.jx)。

#### 跨模块判空

导入函数时，JX 会保留形参和返回值的类型。`as` 只改变本地名字。下例的 `take` 读取 `latest: ?i32` 并返回原值。即使省略返回类型，调用方仍须判空。

```jx
import { take as read } from "./readings"

fn report() {
    const sample = read()
    if sample == null { return }
    print(sample + 1)
}
```

| 场景 | 检查规则 |
| --- | --- |
| `print(read() + 1)` | 编译时报错。先将结果存入局部变量再判空，或写 `(read() ?? 0) + 1` |
| `record(value: read())` | `record` 的 `value` 形参为 `i32` 时，需要先判空。位置实参遵循同一规则 |
| `export const cached = read()` | 下游模块导入 `cached` 时仍须判空。直接引用已有可空变量也保留这个要求 |
| 导入 `export let latest: ?i32` | 调用函数可能改变原模块的 `latest`。调用后要重新判空，或在调用前将读数保存为局部常量 |

#### 省略函数返回类型

顶层函数可以省略返回类型。JX 会检查哪些返回路径可能产生 `null`。判断会沿函数调用、导入别名和直接缓存结果的常量传播，也支持先调用后声明和相互递归。

```jx
export fn read(ok: bool) => lookup(ok)
fn lookup(ok: bool) {
    if ok { return 0 }
}
export fn adjusted(ok: bool) => (read(ok) ?? 7) + 1
```

`lookup(false)` 执行到函数末尾，结果为 `null`。直接写 `read(ok) + 1` 会报错。

`adjusted(false)` 返回 `8`。读数 `0` 会被保留，所以 `adjusted(true)` 返回 `1`。

判空后返回非空值，或用 `??` 提供确定非空的后备值，调用方就无须重复判空。显式返回 `null` 的分支和返回可空变量的分支也会参与检查。

这一步只推断结果是否可能为空。具体标量类型仍由类型标注约束。

#### 可空的回调结果与数组元素

当单方法接口的 `call` 返回 `?T` 时，`read(n)` 和 `read.call(n)` 都可能得到 `null`。直接传递回调或读取数组长度时无须判空。

```jx
interface Read {
    call(n: i32): ?i32
}

const read = fn Read(n) => n < 0 ? null : n
const samples = [read(-1), read(0), read(41)]
const value = samples[1]
if value != null { print(value + 1) }  // 1
print(read.call(-1) ?? 7)             // 7
```

数组字面量含有已知可空的标量表达式时，任一下标的读数都需要判空。即使某个初始位置放入了非空常量，其他代码仍可能通过别名改写该位置。建议像上面一样先保存读数，再判空。

| 来源 | 可以沿哪些路径传递 |
| --- | --- |
| 返回 `?T` 的回调 | 局部别名、接口形参、返回该接口的工厂，以及转发调用结果的导出函数 |
| 含可空表达式的数组字面量 | 直接下标、变量别名、导出数组，以及返回数组或其元素的函数 |

运行 `jx run examples/nullable_reads.jx` 可查看[回调与数组示例](../examples/nullable_reads.jx)。

#### 数组写入与别名

向无元素类型标注的数组写入已知可空值时，后续下标读取和 `pop()` 的结果需要判空。通过别名写入也会影响原数组。对于嵌套数组，判空要求跟随被写入的那一层。

```jx
fn save(n: ?i32) {
    const rows = [[0, "outdoor"]]
    const row = rows[0]
    row[0] = n
    print(rows.length, row.length)  // 1 2
    print((rows[0][0] ?? 0) + 1)
}
save(null)
```

| 场景 | 检查规则 |
| --- | --- |
| `row[0] = n` | `row` 和 `rows[0]` 指向同一行。读取行内任一位置都按可能为空处理 |
| `let b = a` 后执行 `b = [1, "x"]` | 后续通过 `b` 写入新数组，先前指向 `a` 的别名保留原来的判断 |
| `xs: i32[]` 或 `xs: [i32; 2]` | 元素要求非空整数。把 `n: ?i32` 写入下标前要判空，例如 `xs[0] = n ?? 0` |
| `xs.push(n)` | 已知 `xs` 是 `i32[]` 时，未判空会在写入处报错。即使写成 `const alias = xs` 再调用也一样 |

这项检查不会改变数组的运行时类型。`push` 和 `pop` 仍要求可变长度数组。类型来自函数返回值时也会保留，例如 `std.bytes.toU16BE` 返回 `i32[]`。

单独的 `null` 占位保留动态行为。编译器按层跟踪可空性，不区分每个下标。通过函数返回数组时，也可以把读取要求传给调用方。

#### 通过函数改写数组

普通函数通过无类型标注的形参改写数组时，编译器会记录已知可空值写入了哪一层。直接调用结束后，原数组和指向同一行的别名都要按新规则读取。

```jx
fn store(row, n: ?i32) {
    row[0] = n
}
const xs = [10, "outdoor"]
const alias = xs
const before = xs[0]
store(n: null, row: alias)
print(before + 1)          // 11，调用前已保存的值不受影响
print((xs[0] ?? 0) + 1)  // 1，直接写 xs[0] + 1 会报错
```

即使执行 `store(xs, 41)`，后续读取也需要判空。编译器按函数体可能发生的写入检查所有调用。若希望每次都存入整数，可在函数内写 `row[0] = n ?? 0`。

| 场景 | 调用方的检查 |
| --- | --- |
| 位置实参、命名实参、跨模块导入、逐层转发 | 按形参匹配实际数组，支持下标赋值和 `push` |
| 形参先指向新数组，再写入新数组 | 原数组不受影响。若仍通过旧别名写入，原数组仍需判空 |
| 仅在部分分支写入 | 后续读取按可能为空处理 |
| `defer store(xs, null)` | 登记时保存原数组，退出块时才计入写入。之后重新绑定 `xs` 不改变已保存的数组 |
| 调用展开 `...` | 按展开后的固定形参追踪写入。长度未知时保留可能的匹配和默认值 |
| 无类型标注的 `...rows` | `rows[1][0] = x` 会修改第二个剩余实参。单独替换 `rows[1]` 不会修改原数组 |
| 用无类型标注的剩余参数提供写入值 | `dst[0] = values[1]` 按第二个剩余实参判断是否需要判空 |
| 动态回调或解构形参 | 不保证能推断写入。建议显式判空或在写入前提供后备值 |

若函数在清理前返回 `xs[0]`，已读出的标量不受延迟写入影响。若返回 `xs` 本身，调用方读到的数组已执行清理。对 `errdefer`，分析会保守地将块退出时的写入视为可能发生。

#### 写入的值没有类型标注时

如果写入的值来自另一个无类型标注的形参，编译器按每次调用的实参判断。下面的 `copy` 可以处理确定的整数，也可以处理可能为空的读数。

```jx
fn copy(dst, x) { dst[0] = x }
fn read(): ?i32 => null

const fixed = [0, "fixed"]
copy(fixed, 41)
print(fixed[0] + 1)       // 42

const live = [0, "sensor"]
copy(x: read(), dst: live)
print((live[0] ?? 0) + 1) // 1
```

| 调用方式 | 对原本安全的数组有什么影响 |
| --- | --- |
| `copy(xs, 41)` 或 `copy(xs, read() ?? 0)` | 不增加判空要求 |
| `copy(xs, read())` 或 `copy(xs, null)` | 后续读取需要判空 |
| `if x != null { copy(xs, x) }` | 实参已经收窄，不增加判空要求 |
| 函数体改成 `dst[0] = x ?? 7` | 写入前已经处理空值，不增加判空要求 |

已有的判空要求不会因为一次非空写入而消失。参数按源码顺序求值，后一个参数改写数组不会改变前面已读出的标量。

#### 省略写入值或目标数组时

普通函数省略参数时，编译器按声明顺序分析默认表达式。默认值可以来自定义模块中的函数，也可以引用前面的形参。

```jx
fn store(dst, reading = null, value = reading) { dst[0] = value }
const row = [0, "sensor"]
store(row, value: 41)
print(row[0] + 1)        // 42
store(row)
print(row[0] ?? 0)       // 0
```

| 调用 | 对原本安全的数组有什么影响 |
| --- | --- |
| `store(row)` | 两个默认值依次生效，读取需要判空 |
| `store(row, 0)` | `value` 取到显式传入的 0，可直接读取 |
| `store(row, value: 41)` | 跳过 `value` 的默认表达式，可直接读取 |
| `store(row, 41, null)` | 显式传入的空值覆盖默认值，读取需要判空 |

若默认表达式本身会改写数组，显式传参也会跳过这次写入。若目标数组默认为 `grid[0]`，写入会影响原行的别名。使用 `defer` 时，默认表达式随调用一起延迟执行。

若默认值是 `x = src[0]`，读取发生在所有显式实参和前面的默认值求值之后。此时若 `src` 已经被改写，`x` 会读到新值。直接传入 `src[0]` 则保留该实参求值时的标量。

这项推断支持跨模块转发。对运行时才能确定类型的值，建议显式判空或提供后备值。

#### 展开数组传参时

```jx
fn put(dst, x = null) { dst[0] = x }
const row = [0, "sensor"]
put(...[row], ...[41])
print(row[0] + 1)   // 42
put(row, ...[])
print(row[0] ?? 7)  // 7
```

直接展开数组字面量时，编译器逐个匹配元素。空数组不占位置，`...[null]` 则显式传入一个空值。展开已声明为 `[T; N]` 的数组时，编译器使用固定长度。

刚用数组字面量初始化的变量也有已知长度。调用其他函数或方法后，数组可能经别名增减元素，编译器会放弃这条临时信息。

若 `xs` 长度未知，`put(row, ...xs)` 可能省略 `x`，后续读取需要判空。对于 `put(row, ...xs, 41)`，能通过参数数量检查的调用中，`xs` 必须为空，`x` 一定是 41。

多个长度未知的数组同时展开时，编译器会合并可能传给同一形参的值。某些运行时安全的调用也可能需要判空。可在调用前先用 `??` 提供后备值。

运行 `jx run examples/nullable_spreads.jx` 可对照[空数组、可空读数和延迟写入](../examples/nullable_spreads.jx)。

#### 剩余参数中的共享数组

调用 `store(null, a, b)` 时，若函数声明为 `fn store(x, ...rows)`，则 `rows[1]` 引用 `b`。

执行 `rows[1][0] = x` 后，计算 `b[0] + 1` 前需要判空。若 `a` 与 `b` 是不同数组，`a[0]` 不受影响。

直接替换 `rows[1]` 只改变本次调用的槽位。若替换前已保存 `const old = rows[1]`，通过 `old[0]` 写入仍会影响 `b`。

若改成 `rows[1] = dst` 再调用 `store(x, ...rows)`，写入会影响 `dst`。下标、展开长度或转发位置无法确定时，编译器会对可能被写入的数组要求判空。

#### 从剩余参数中取值写入数组

```jx
fn copy(dst, ...values) {
    dst[0] = values[1]
}

const a = [0, "a"]
const b = [0, "b"]
copy(a, null, 41)
copy(b, 41, null)
print(a[0] + 1, b[0] ?? -1) // 42 -1
```

`copy` 只读取第二个剩余实参。若函数改为读取运行时下标 `values[i]`，任何可能被选中的空值都会让调用方需要判空。

同一组剩余参数可以同时提供目标数组和写入值。例如 `fn put(...xs) {xs[0][0] = xs[1]}` 中，`put(a, null)` 会使 `a[0]` 需要判空。

替换槽位只影响之后从该位置取出的值。提前保存的标量和 `defer` 登记时捕获的实参保持原值。要保证写入非空，可在赋值前判空或使用 `??`。

#### 数组判空示例

运行 `jx run examples/nullable_rest_sources.jx` 可查看[按位置复制和提供后备值](../examples/nullable_rest_sources.jx)。

运行 `jx run examples/nullable_rest.jx` 可查看[延迟写入前后的读数](../examples/nullable_rest.jx)。

运行 `jx run examples/nullable_defaults.jx` 可查看[默认值和命名覆盖](../examples/nullable_defaults.jx)。

运行 `jx run examples/nullable_copy.jx` 可查看[同一函数接收不同实参](../examples/nullable_copy.jx)。

运行 `jx run examples/nullable_calls.jx` 可查看[跨函数更新和读取](../examples/nullable_calls.jx)。

运行 `jx run examples/nullable_writes.jx` 可查看[嵌套写入与默认值](../examples/nullable_writes.jx)。

运行 `jx run examples/modules/nullable.jx` 可查看带状态的读数示例。

- [读数模块](../examples/modules/readings.jx)的 `take()` 返回上一次的读数，并清空记录。
- [调用方](../examples/modules/nullable.jx)先判空，再对读数加一。

### 重新赋值与类型变化

在 VM 和 Linux x86-64 默认 `jx build` 中，未标注类型的 `let` 变量和普通形参可以改存其他类型的值。先求出右侧的值，再更新变量。右侧抛错时，这次赋值不会覆盖旧值。

```jx
let x = 1
const old = x
x = "hello"
print(old + 1, x.length)
x = 3.14
print(x)
x = [1, 2, 3]
print(x[2])

fn pick(value, flag:bool) {
    if flag { value = "ready" }
    return value
}
print(pick(7, false), pick(7, true))
```

```text
2 5
3.14
3
7 ready
```

`let x:i32 = 1` 仍受 `i32` 约束，`const` 仍禁止重新赋值。变量改存另一个数组时，先前保存的引用仍指向原数组。数组元素和结构体字段继续遵守各自的写入规则。

Linux 默认后端对顺序赋值按新值推断类型。分支和循环可能留下不同类型时，运行时保留实际类型。Rust 参考后端仍要求可变绑定保持静态类型。

### 数值与溢出

**从 v0.1.3 迁移**：JX 源文件和代码模块统一用 `.jx`，请同时修改路径和导入语句。原 `.js` 代码不能只改后缀就假设行为不变。文件、REPL 和 `-e` 遵守同一套规则：

- `i32` 范围内的裸十进制整数字面量默认为 `i32`。超出该范围时自动使用 `i64`，超出 `i64` 范围则在编译期拒绝；[`u64` 上下文](#u64)中可写到 18,446,744,073,709,551,615。
- 在直接初始化 `i64` 变量、形参、返回值、字段或数组元素时，小整数字面量也按 `i64` 处理。替换数组行、写入字段或调用 `push` 时先求值，再转换结果。
- 例如 `const xs:[[i64;1];1]=[[1]]` 后执行 `xs[0]=[2147483647+1]` 会报 `i32 overflow`。改为 `xs[0]=[i64(2147483647)+1]` 即可。
- `i32` 与 `i64` 的算术、比较和赋值到 `i64` 位置会无损加宽。`i64` 赋给 `i32` 必须显式写 `i32(x)`，并在运行时检查范围。两种整数的加、减、乘和取负检查溢出；整数对零取余报错。
- 带小数点或指数的字面量（如 `3.5`、`1e6`）是 `f64`。`i32` 与 `f64` 保持自动提升；`i64` 与 `f64` 必须先显式调用 `i64(x)` 或 `f64(x)`。内置 `/` 始终产生 `f64`，所以不能直接用于 `i64`。
- `i32(x)`、`i64(x)`、`f64(x)` 在有符号整数和浮点数之间转换。浮点转整数只接受有限、范围内且没有小数部分的值。`f64(i64)` 按 IEEE 754 舍入。

例如 `print(2147483647 + 1);` 仍报 `i32 overflow`，而 `print(2147483648 + 1);` 输出 `2147483649`。`1 == 1.0` 为真；`i64(1) == 1.0` 必须先显式转换。

### 无符号范围检查与字节序

处理二进制数据时，可在输入或写回时检查整数能否放进指定宽度。三个转换都只接受一个位置参数，求值一次。VM、Linux x86-64 JIT、默认 JX 和 Rust 后端均支持。

| 写法 | 可接受的整数范围 | 结果类型 | 字节数 |
| --- | --- | --- | --- |
| `u8(x)` | 0 到 255 | `i32` | 1 |
| `u16(x)` | 0 到 65,535 | `i32` | 2 |
| `u32(x)` | 0 到 4,294,967,295 | `i64` | 4 |

输入可以是 `i32`、`i64` 或数值恰为整数的有限 `f64`。`-0.0` 得到 0。负值、小数、非有限值和超限值在转换处报错，不截断、不回绕。布尔值和字符串不能转换。

这些名字目前用于调用。声明类型仍写 `i32` 或 `i64`，后续运算按结果类型检查溢出。需要把结果写回一个字节时，再调用 `u8`。

```jx
const byte: i32 = u8(255)
print(byte + 1)                 // 256
print(u32(4_294_967_295) + 1)   // 4294967296
// print(u8(byte + 1))          // expected an in-range u8 integer
```

转换检查的是实参求值后的数值。`0xFFFF_FFFF` 仍按 `i32` 解释成 -1，所以 `u32(0xFFFF_FFFF)` 会报错。需要最大值时写 `u32(4_294_967_295)`。

**字节序**仅影响多个字节的排列。大端先放最高有效字节，小端先放最低有效字节。处理 32 位值时，先把高位部分加宽至 `i64` 再左移，避免 `i32` 符号位影响结果。

在仓库根目录运行 `jx examples/byte_order.jx`。[示例](../examples/byte_order.jx)按两种顺序拆分并还原 2,309,737,967。这里的数组保存逐字节数值，元素仍为 `i32`。

```text
[137, 171, 205, 239] [239, 205, 171, 137]
2309737967 2309737967 true true
```

### u64

`u64` 是无符号 64 位整数，范围为 0 到 18,446,744,073,709,551,615，可标注变量、形参、返回值、字段和数组元素。

| 运行方式 | 支持情况 |
| --- | --- |
| VM | 完整支持 |
| 默认 JX 后端（x86-64 Linux） | 构建结果与 VM 的输出、错误和位置一致。对象、动态属性、先赋 `null` 的变量和混合类型数组也可存放 `u64`，两处[限制](#u64-动态值的编译限制)除外 |
| `--jit` | 用到 `u64` 的函数留在 VM 执行，其他函数照常编译 |
| C11 导出 | 支持，动态值中的 `u64` 除外 |
| Rust、LLVM、Windows、AArch64 | 在输出前报错，指向首个用到 `u64` 的位置或导入 `u64` 辅助函数的位置 |

| 写法 | 规则 |
| --- | --- |
| `u64(x)` | 接受非负 `i32`、`i64`，以及有限、无小数且小于 2⁶⁴ 的 `f64`。负值、小数和超限值报错 |
| 字面量 | 非负整数字面量在 `u64` 声明、形参（含命名参数和方法调用）、返回值、字段、数组元素中，以及与 `u64` 并列的运算中按 `u64` 处理 |
| 写入 | 给声明为 `u64` 的变量、字段、数组元素赋值，以及对 `u64[]` 调用 `push` 时，非负字面量同样按 `u64` 处理。未声明类型的变量或数组保留原值类型 |
| 混合数组 | 数组字面量中有 `u64` 元素时，其余非负整数字面量也按 `u64` 处理，如 `[2, u64(1)]` |
| 条件表达式 | 结果保留所选分支的类型。`(c ? 0 : u) + u64(1)` 选中 `0` 时报错，请写成 `(c ? u64(0) : u) + u64(1)`。声明为 `u64` 的位置仍按 `u64` 读取两个分支 |
| 超过 `i64` 的字面量 | 用于声明、返回值、实参和运算；赋值时写 `u64(18446744073709551615)` |
| 混用 | `u64` 与 `i32`、`i64`、`f64` 变量混用、互相赋值或传参，都须显式写 `u64(x)`、`i64(x)`、`i32(x)` 或 `f64(x)`。收窄检查范围，`f64(x)` 按 IEEE 754 舍入 |
| 算术 | 加、减、乘检查上溢和下溢；对零取余报错；取负只接受 0。内置 `/` 产生 `f64`，不能直接用于 `u64` |
| 比较与位运算 | 比较按无符号值；`&`、`\|`、`^`、`~` 作用于全部 64 位；`>>` 与 `>>>` 都补零，移位次数须在 0–63 |
| 输出 | `print`、`String(x)`、模板字符串和 `JSON.stringify` 直接输出完整十进制，不经浮点舍入 |

```jx
const top: u64 = 18446744073709551615
print(top >> 63, top - 1)            // 1 18446744073709551614
let n = u64(5)
n += 1                               // 字面量按 u64 处理
// print(n + i64(1))                 // u64 and i64 require an explicit conversion
```

函数作为动态调用目标时，字面量实参仍按形参类型转换；其他类型的变量须先显式转换。八字节的大端和小端拆分与还原见 [`std.bytes`](#stdbytes-utf-8-校验与字节序)。

#### u64 动态值的编译限制

以下两种写法在 VM 中正常，编译后的程序会报错停止，不会得到错误结果。

| 写法 | 编译后的程序 | 替代写法 |
| --- | --- | --- |
| 改写对象中未声明类型的数组，如 `const o = {a: [u64(1), 2]}` 后执行 `o.a[0] = 9` | 报告不能改变元素类型 | 先声明 `const a: u64[] = [1, 2]`，再放入对象 |
| 对动态值调用 `min`、`max`，其中有 `f64`，或 `i64` 与 `i32` 并列 | 报告 `min expects two numbers` | 先转换，如 `min(i64(o.m), i64(2))`；`f64` 请用比较和条件表达式 |

### 进制与位运算

- `0b1010`、`0o755`、`0xFF` 分别表示二、八、十六进制整数，前缀不区分大小写。表达式中按 32 位补码解释，例如 `0xFFFF_FFFF` 为 `-1`，`0x8000_0000` 为 `-2147483648`。超过 32 位的值报错，不截断。定长数组的长度位置按非负大小读取。
- `_` 只能放在同一段的两个合法数字之间，例如 `1_000_000`、`0b1010_0101`、`1.2_5e1_0`；`0x_FF`、`1__2`、`1_` 不合法。
- `&`、`|`、`^`、`~` 分别是按位与、或、异或、取反，接受 `i32` 或 `i64`；混合时把 `i32` 加宽为 `i64`。不会把 `f64`、布尔值或字符串转成整数。相等比较优先于按位与，检查标志位请写 `(flags & mask) != 0`。
- `<<` 左移，低位补零；`>>` 算术右移，高位补符号位；`>>>` 逻辑右移，高位补零。`i32` 的次数须在 0–31，`i64` 的次数须在 0–63；越界在实际执行时报错，不取模。
- `&=`、`|=`、`^=`、`<<=`、`>>=`、`>>>=` 可更新变量、数组元素和可写字段。先定位目标并读取旧值，再计算右侧；目标和下标各求值一次。

```typescript
let flags = 0b0101;
flags |= 0b0010;
flags &= ~0b0001;
print(flags, (flags & 2) != 0); // 6 true
print(-8 >> 1, -8 >>> 1);      // -4 2147483644
```

### 标注写法

```typescript
let 分数: i32 = 42;
const 比例: f64 = 0.5;
let 已完成: bool = false;
const 问候: string = "你好";
let 坐标: [i32; 2] = [10, 20];
let 名单: string[] = [];
```

| 类型 | 说明 |
| --- | --- |
| `i32`（`int32`） | 有符号 32 位整数。`i64` 收窄必须显式调用 `i32(x)` 并检查范围。 |
| `i64`（`int64`） | 有符号 64 位整数。VM、Rust 严格 AOT、Linux x86-64 JIT 与独立 ELF 均支持。见[示例](../examples/int64.jx)。 |
| `u64` | 无符号 64 位整数，VM 和默认 JX 后端支持。与其他数值类型须显式转换，见 [u64](#u64)。 |
| `f64`（`float64`） | 64 位浮点数。`i32` 可自动提升；`i64` 必须显式调用 `f64(x)`。 |
| `bool` | `true` 或 `false`；标注 `bool` 不会把数值自动转换成布尔值。 |
| `string` | 不可变字符串，支持单引号或双引号。转义包括 `\n`、`\t`、`\r`、`\\`、`\'`、`\"`。 |
| `[T; N]` | 元素类型为 `T`、恰有 `N` 个元素的定长数组，`N` 为非负整数字面量。 |
| `T[]` | 元素类型为 `T` 的动态数组，可增减长度。可以嵌套，例如 `[i32; 2][]` 是由定长数组组成的动态数组。 |

VM 中省略标注的绑定、参数或返回类型是动态的。v0.4.0 已移除 `undefined` 表达式，旧源码请改用 `null`。判断键是否存在请用 [JSON.has](#json开发版)。

`null` 可在 VM 和独立 ELF 中使用。它不能写在类型标注里，Rust 严格 AOT 也不支持它。当前版本对语句、表达式（含后缀链）和类型的嵌套设有 64 层保护。

### 数组写入的位宽与条件表达式的目标类型

下列规则自 v0.3.0 起适用。

- `const a=[i64(1)]` 只指定了初值的位宽。再写 `a[0]=-1`，VM 存入 `i32`，所以 `a[0]>>>1` 得到 `2147483647`。两种严格 AOT 都拒绝这次写入。
- 需要 64 位结果时，可声明 `a: [i64; 1]` 或写 `a[0]=i64(-1)`。严格 AOT 也会检查整行替换。无法证明别名仍受原类型约束时，请显式标注类型。
- 若形参、变量或字段声明了接口或父类，三元表达式的两支可以返回不同的实现或子类。两支都须满足声明的类型，运行时只求值选中的一支。

```jx
const a: [i64; 1] = [i64(1)]
a[0] = -1
print(a[0] >>> 1) // 9223372036854775807

interface R { get():i32 }
class A:R { get()=>1 }
class B:R { get()=>2 }
fn use(r:R):i32 => r.get()
print(use(true ? A() : B()))  // 1
print(use(false ? A() : B())) // 2
```

## 4. 控制流与函数

- `if 条件 { … } else { … }` 只执行选中的分支，`else` 可省略，也可接 `if`。`while 条件 { … }` 在每轮前检查条件。省略条件外层括号时，条件后必须接花括号块。`if (条件)`、`while (条件)` 仍可接块或单条语句。
- 为区分块和结构体构造，`if ready { … }` 中的 `{` 开始语句块。在条件中直接构造结构体时加括号，如 `if (Flag { on: true }.on) { … }`。函数实参中的构造不需要额外括号。
- 如果以 `(表达式)` 开头，随后的 `-` 或 `[` 也可能开始一条合法的旧式单语句。两种解释都成立时保留旧写法。遇到这种情况给整个条件加括号，例如 `if ((a) - 1 == b) { … }`，或简写成 `if a - 1 == b { … }`。
- `for (初始化; 条件; 步进) { … }` 先初始化一次，然后每轮依次检查条件、执行循环体、执行步进。三部分均可留空，省略条件视为 `true`。在初始化处声明的变量仅在这个循环中可见。
- `do { … } while (条件);` 先执行一次循环体，再判断是否重复。循环体必须加花括号。
- `switch (值) { case 表达式: … default: … }` 只计算一次待匹配值。按源码顺序使用严格相等比较，命中就停止计算后续标签。都不匹配时执行 `default`，没有则跳过。`default` 可在中间，最多一个。每个分支有独立块作用域；不写 `break` 会继续执行后续分支的语句。
- `break` 退出最近的循环或 `switch`。`continue` 只作用于最近的循环，即使它写在 `switch` 里。`for` 的 `continue` 仍执行步进；`while` 和 `do…while` 的 `continue` 转到条件检查。

```typescript
let i = 0;
do {
    i++;
    switch (i) {
        case 1: continue;
        case 2: print("二"); break;
        default: print(i);
    }
} while (i < 3); // 依次输出 二 和 3
```

- **从 v0.1.3 迁移**：`if`、`while`、`do…while`、`for`、三元表达式的条件和 `!` 的操作数必须是 `bool`，不再按真值隐式转换。整数是否非零写 `count != 0`，字符串是否非空写 `name.length > 0`。`for (;;)` 仍合法。

```typescript
function sumOddBelow(limit: i32): i32 {
    let sum: i32 = 0;
    for (let i = 0; i < limit; i += 1) {
        if (i % 2 == 0) {
            continue;
        }
        sum += i;
    }
    return sum;
}
console.log(sumOddBelow(6)); // 9
```

### `for in` 遍历

```typescript
for n, i in 10..13 { print(i, n) }  // 依次输出 0 10、1 11、2 12
for ch in "甲🙂乙" { print(ch) }    // 三个 Unicode 标量
for [x, y], i in [[1, 2], [3, 4]] { print(i, x + y) }
class UserInfo(name: string, age: i32 = 18)
const users = [UserInfo("张三"), UserInfo("小李", 21)]
for {name: who, age}, i in users { print(i, who, age) }
```

- `for 元素 in 源 { … }` 要求花括号。需要索引时写 `for 元素, 索引 in 源`，名字自定，索引是从零开始的 `i32`。只有请求索引并取到超出 `i32` 的位置时才报索引溢出。`continue` 进入下一项，`break` 结束当前遍历。
- 仅循环头可用 `起点..终点`。端点按从左到右各求值一次，要求 `i32`，包含起点、不包含终点，步长为 1。起点不小于终点时不执行。按需取值，不创建整个数组。
- 数组或字符串表达式只求值一次。字符串按 Unicode 标量遍历，索引不是 UTF-8 字节偏移。数组以初始长度为上限，轮到某个位置才读取它；写入后续元素会生效，超过原长度的新增项不遍历，若下一个位置已经不存在则结束。重新绑定源变量不会切换正在遍历的数组。
- 每轮创建新的局部变量，可遮蔽外层同名变量。给元素或索引重新赋值不会改写原数组或迭代进度；若元素本身是共享对象，修改其字段仍对其他引用可见。

### 块级清理：`defer` 与 `errdefer`

```jx
fn put(free: i32[], slot: i32): i32 {
    return free.push(slot)
}

fn work(free: i32[], n: i32): i32 {
    const slot = free.pop()
    defer put(free, slot)
    errdefer print("回滚", slot)
    return slot % n
}

const free: i32[] = [5, 7]
print(work(free, 3), free) // 1 [5, 7]
```

`work` 先取出 7，计算返回值 1，再归还 7，调用方看到的是恢复后的数组。把 `3` 改成 `0`，取模出错，先输出 `回滚 7`，再归还 7；调用方的 `print` 不执行。`errdefer` 只执行指定的补救动作，不会自动撤销之前的修改。

- **登记**：写 `defer print(...)` 或 `defer 函数名(...)`，`errdefer` 同理。关键字和调用名在同一行。支持位置实参、跨模块的普通 JX 函数和具名导入的标准库函数（例如 `defer close(b)`），暂不支持方法、命名实参、借用助手作为清理目标或任意语句块。`defer(...)` 仍是对名为 `defer` 的函数的普通调用。
- **求值**：显式实参在登记时从左到右各计算一次，包括 `errdefer`。实参出错则不登记这一条。保存的是值而非变量槽；数组、结构体仍共享对象，重新绑定变量不会改换已保存的对象。函数体和省略参数的默认表达式等到清理时才执行，返回值丢弃。
- **顺序**：离开当前块时按登记的逆序检查每条记录。普通结束、`return`、`break`、`continue` 和 `switch` 贯穿只执行所离开作用域的 `defer`。每轮循环、每个分支都有自己的作用域。顶层在该模块初始化结束时清理，REPL 在每次输入结束时清理。`jx check`、格式化和编译本身不执行清理。
- **失败**：出现 JX 运行时错误后，尚未处理的 `defer` 和 `errdefer` 都会执行。若清理本身出错，保留首次出错的位置与原因，继续处理剩余记录；已经跳过的记录不会重放。清理函数按自身的成功或失败决定是否执行内部的 `errdefer`。清理函数嵌套上限为 16 层，同一层多条登记不累计深度。
- **借用**：可以用 `defer print(raw p[0])` 保存读出的标量，不能保存借用 `p`。若退出内层块时调用的函数可能破坏后续仍要使用的外层借用，编译器会拒绝。仅在出错时执行的清理不会影响正常路径上的后续访问。
- 每条登记最多调用一次；对同一资源登记两次是两个独立调用。此功能不提供唯一所有权、强制关闭或进程崩溃后的清理保证。异步取消尚未接入。另见[提前返回示例](../examples/cleanup.jx)和[批量槽位归还](../examples/bench/cleanup.jx)。

### 异常处理

用 `try` 保护可能失败的代码，最近的 `catch` 接收首个错误的消息。

运行 `jx run examples/exceptions.jx` 即可试用[完整示例](../examples/exceptions.jx)。

```jx
try {
    defer print("释放资源")
    throw "数量不能为负"
} catch (err) {
    print("输入错误", err)
}
print("继续执行")
```

程序依次打印 `释放资源`、`输入错误 数量不能为负` 和 `继续执行`。将 `throw` 换成 `print(1 % 0)`，同一处理块会收到 `remainder by zero`。

| 写法 | 行为 |
| --- | --- |
| `throw message` | 表达式从同一行开始。值必须是字符串，其他类型产生 `throw expects a string` 运行错误。 |
| `throw (message)` | 空格保留抛出语义。紧贴括号的 `throw(message)` 调用名为 `throw` 的函数。 |
| `catch (err)` | `err` 是处理块内的只读字符串。用 `throw err` 再次抛出，交给更外层的处理器。 |
| `defer` 和 `errdefer` | 进入处理块前逆序执行已登记的清理。后续清理失败不会替换首错。正常离开处理块后外层继续按正常路径执行。 |
| 未捕获的错误 | 程序向标准错误输出一次诊断。诊断转义控制字符，处理块收到的字符串保留原文。 |

`jx run`、`jx check` 和 Linux x86-64 的两种构建后端都识别异常语法。使用 `--jit` 时，包含异常处理的函数由 VM 执行。

各后端原有的类型和标准库限制仍然适用。例如，动态 `JSON.parse` 可用 VM 或 Linux x86-64 的 `--backend=jx` 运行。

在 `parallel` 内捕获局部异常后，仍可向同一任务组提交工作。异常离开内层任务组时，先清理该组，再进入外层的 `catch`。

编译错误无法用 `catch` 捕获。暂不支持 `finally` 或按类型筛选异常。需要无论成功或失败都执行的动作时，使用 `defer`。

### 函数声明

函数只能在顶层声明，写作 `function 名称(参数: 类型, ...): 返回类型 { … }`（VM 可省略类型，也可用 `fn` 代替 `function`）。支持多条语句、局部变量、提前返回和递归。调用时必须提供所有必选参数，不能多传。同一模块的函数可以前向调用；函数访问的顶层变量必须已执行完初始化。`return` 只能用于函数内，返回表达式必须从同一行开始。未标注返回类型时，`return;` 或自然结束会返回 `null`；标注后所有正常返回路径都必须返回值，抛出异常的路径除外，静态检查把 `while` 和 `for` 视为可能执行零次；`do…while` 的循环体至少执行一次。

### 参数默认值与命名调用

必选参数写在前面，末尾的参数可用 `= 表达式` 指定默认值。先求值实参，再从左到右计算省略的参数。默认表达式可以读取前面的参数和定义模块中的名字，不能提前读取自己或后面的参数。每次调用重新计算用到的默认值；传入 `0`、`false`、空串或显式 `null` 都不代表省略，仍需通过类型检查。

```typescript
fn area(width: i32, height: i32 = width): i32 => width * height
print(area(4), area(4, 0)); // 16 0
```

普通函数、`class` 构造入口和实例方法都接受命名参数。位置参数在前，后面可以按任意顺序写 `参数名: 表达式`，也可以全部用名字。显式实参按**调用处的书写顺序**各计算一次，之后才按**形参声明顺序**补默认值。即使显式传入后一个参数，也不能在前面的默认表达式中提前读取它。

```typescript
fn price(count: i32, unit: i32 = 10, fee: i32 = 0): i32 => count * unit + fee
print(price(2, fee: 3))             // 23
print(price(unit: 8, count: 2))     // 16
```

漏传必选参数、使用未知名字、重复传同一参数（包括先按位置再按名字）或在命名参数后写位置参数均报错。改动对外参数名会影响按名调用的代码。内置 `String`、输出语句和内置方法仍只接受位置参数。

### 函数剩余参数和调用展开

普通函数可以把剩余的位置参数收集为一个新数组，也可以在调用时用 `...` 把数组拆成多个位置参数。

```typescript
fn report(label = "total", ...values: i32[]) {
    print(label, JSON.stringify(values))
}

const row = [2, 3]
report()                        // total []
report("mixed", 1, ...row, 4)    // mixed [1,2,3,4]
report(null, ...row)            // null [2,3]
```

| 写法 | 规则 |
| --- | --- |
| `fn f(head, ...tail)` | 先绑定 `head`，其余参数组成 `tail`。剩余参数只能放在末尾，不能声明默认值 |
| `fn f(...xs: i32[])` | 可指定动态数组类型。省略类型时，数组可包含不同类型的值 |
| `f(...a, x, ...b)` | 按顺序求值，每个数组立即展开一层。后续表达式无法替换已复制的槽位，嵌套值仍共享 |
| `pair(...xs)` | 固定参数函数也可接收展开。按展开后的数量检查参数，仅缺参时使用默认值，显式 `null` 保留 |

展开项必须是数组，包括 `JSON.parse` 解析出的数组。展开失败会跳过后续实参和函数体。剩余参数不能点名传入，同一次调用也不能混用命名参数和展开。

普通函数及其导入别名支持调用展开。类构造器也可用 `Point(...xy)`，类声明中的 `...Engine` 仍表示组合。方法、闭包和内建调用暂不支持展开。

`defer f(...xs)` 在登记时展开并保存数组中的值。参数数量、参数类型及缺省值在清理调用时处理。要对收集到的数组使用 `push` 或 `pop`，需声明 `...xs: T[]`。

若展开值会写入数组，参见[展开数组传参时](#展开数组传参时)和[剩余参数中的共享数组](#剩余参数中的共享数组)。

见[可运行示例](../examples/variadic.jx)。展开与剩余参数支持 VM、默认 Linux x86-64 ELF、自举字节码和自举 ELF，Rust 参考后端暂未支持。

### 表达式函数与递归

具名函数用 `=>` 自动返回一个表达式的值。前面的 `area` 等价于 `{ return width * height; }` 形式的函数体。`fn`、`function`、`export fn` 和 `export function` 都可以这样写。

具名函数的 `=>` 之后可换行，`=> { x, y }` 返回动态对象。多条语句仍使用普通函数体。表达式体和块函数都支持按调用点推断。匿名函数参见下文的 Lambda 表达式。

### 按调用点推断函数类型

```typescript
fn add(a, b) => a + b
fn twice(x) => add(x, x)
fn sum(n, acc = 0) => n == 0 ? acc : sum(n - 1, acc + n)
print(twice(21), twice("好"), add(4, 5)) // 42 好好 9
print(sum(100)) // 5050
```

- 同一份源码可在 VM 运行，也可用 `jx build` 严格编译。VM 不用第一次调用锁定类型；严格 AOT 为可确定的参数类型组合生成独立实现，相同组合可复用。显式写出的参数和返回类型仍有效，可只标注需要限制的部分。
- 命名参数按名字匹配后参与推断。未标注的可选参数若省略，从默认表达式推断；若显式提供，从实参推断，不执行默认表达式。推断不改写 `.jx`，不把推断类型当成新的赋值转换规则。
- Rust 严格 AOT 要求每个实现都在所有路径返回同一静态类型。Linux x86-64 默认 `jx build` 支持未标注返回类型的函数在不同路径返回不同的值，执行到函数末尾时返回 `null`。
- 递归可从基础分支推断。纯循环依赖、没有任何调用的未标注参数、缺少元素类型的空数组等可能需要补充标注。例如 `fn first(xs: i32[]) => xs[0]`。
- 编译器限制推断工作量，当前每个函数最多生成 64 个按参数推断的实现，整个模块图最多 4096 个。目标后端不支持的类型不会因为省略标注而变成 `i32`。

Linux x86-64 默认后端允许没有调用入口的私有递归环省略签名。每个函数都必须只做一次尾调用，把每个参数原样传给下一个函数一次，顺序可以调整。参数必须是未标注类型的普通必选参数。

#### 用布尔条件选择租约数组的层数

在 Linux x86-64 默认后端，下面两次调用分别返回二维和一维数组。第一次创建的读租约随 `rows` 离开作用域而释放。第二次复用外层的 `r`，因此仍然不能关闭 `b`。

```jx
import {buffer, borrowRead, read, tryClose} from "std.resource"
fn pick(a, r, nested) {
    if nested { return [[borrowRead(a)]] }
    return [r]
}
const a = buffer(1)
const b = buffer(1)
const r = borrowRead(b)
{
    const rows = pick(a, r, true)
    print(read(rows[0][0], 0), tryClose(a)) // 0 false
}
{
    const row = pick(a, r, false)
    print(read(row[0], 0), tryClose(a), tryClose(b)) // 0 true false
}
```

这种推断适用于带资源实参的普通函数。函数只用必选参数，至少一个参数和返回值省略类型标注。开头的 `if` 直接检查形参，两条路径各自只返回一个数组字面量。

直接传入 `true` 或 `false` 时，编译器为两条路径分别生成代码。如果条件在运行时才能确定，默认后端会保留实际选中的定长租约数组类型。实参仍按源码顺序求值，按名字传参也一样。

下面的 `relay` 原样转交结果。`deep` 在循环中变化，每轮都要按本次返回的层数取租约。

```jx
import {buffer, borrowRead, read, release, tryClose} from "std.resource"
fn pick(a, r, nested) {
    if nested { return [[borrowRead(a)]] }
    return [r]
}
fn relay(deep, a, r) => pick(a, r, deep)
const a = buffer(1)
const b = buffer(1)
const r = borrowRead(b)
for i in 0..2 {
    const deep = i == 0
    const v = relay(r: r, deep: deep, a: a)
    if deep { print(read(v[0][0], 0), tryClose(a)) } // 0 false
    else { print(read(v[0], 0), tryClose(b)) }      // 0 false
}
print(tryClose(a), tryClose(b), release(r), tryClose(b)) // true false true true
```

转交函数可以计算条件，例如 `fn flip(a, r, flat) => pick(a, r, !flat)`。也可以用提前返回或 `?:` 在 `pick(a, r, true)` 和 `pick(a, r, false)` 之间选择。

写成 `pick(a, r, ...[deep])` 时，缓冲区和租约要在第一次展开前显式传给必选参数。条件只求值一次。离开作用域时，只有本次调用新建的租约会自动释放。

转交函数也可以选择不同的来源。下面两次调用都返回二维数组。第一次使用新租约，第二次借用已有的 `r`。两个局部变量离开作用域后，只有 `a` 能立即关闭。

```jx
import {buffer, borrowRead, read, release, tryClose} from "std.resource"
fn left(a, r, deep) {
    if deep { return [[borrowRead(a)]] }
    return [r]
}
fn right(a, r, deep) {
    if deep { return [[r]] }
    return [borrowRead(a)]
}
fn choose(a, r, first, deep) => first ? left(a, r, deep) : right(a, r, deep)
const a = buffer(1)
const b = buffer(1)
const r = borrowRead(b)
{
    const x = choose(a, r, true, true)
    const y = choose(a, r, false, true)
    print(read(x[0][0], 0), read(y[0][0], 0)) // 0 0
}
print(tryClose(a), tryClose(b), release(r), tryClose(b)) // true false true true
```

运行时可取数组的 `.length`、按下标读取或将取得的租约交给 `read`、`write`、`release`。下标越界、多取一层或把数组交给 `read` 都会报错，可用 `try` 捕获。

这项支持限于元素最终为租约的定长数组。不同层数的结果不能当成任意动态对象使用。Rust 参考后端仍要求各路径返回同一静态类型。

#### 不同分支返回不同类型

在 Linux x86-64 默认后端，未标注类型的条件表达式和多个 `return` 可以在标量、数组、普通对象和 `null` 之间选择。只执行选中的分支，并保留实际值的类型。显式声明的目标类型仍然生效。

```jx
fn pick(flag:bool) => flag ? 2147483647 : 0.25
fn describe(flag:bool) {
    if flag {return "ready"}
    return 42
}
fn test(flag:bool) {
    const n = pick(flag)
    try {print(n + 1)} catch(e) {print(e)}
    print(describe(flag))
}
test(true)
test(false)
```

```text
i32 overflow
ready
1.25
42
```

第一次调用保留 `i32` 的溢出检查，第二次执行浮点加法。`flag ? [] : "skip"` 中的空数组长度为零。单独的空数组仍需指定元素类型，例如 `const a:i32[] = []`。

#### 尾调用与递归

`return f(x);` 中 `f` 的调用处于尾位置；`return 1 + f(x);` 则不是。VM 在尾位置、当前没有待执行的清理且调用方与被调用方的返回类型相同时复用调用帧（两个都未标注也算匹配）。这也适用于在返回位置的三元表达式中直接调用函数的分支。普通调用有 1024 层深度限制。下面的相互尾递归可运行一百万步。严格 AOT 将返回类型相同、目标可确定的直接或相互尾递归编译成循环，包括函数与实例方法之间的跨模块尾调用；有待执行清理的返回路径必须先等被调用方返回，不能复用帧。非尾递归仍使用原生栈。含清理的严格 AOT 程序会检查普通调用的 1024 层上限，但这不保证原生栈永不耗尽。

```typescript
function even(n: i32): bool {
    return n == 0 ? true : odd(n - 1);
}
function odd(n: i32): bool {
    return n == 0 ? false : even(n - 1);
}
print(even(1000000)); // true
```

## 5. 数组与字符串

### 混合元素数组

在 VM 和 Linux x86-64 默认 `jx build` 中，未标注类型的数组字面量可以混放整数、浮点数、布尔值、文本、`null`、数组和对象。各项从左到右求值一次，保留各自的类型。

```jx
let x = 1
x = [1, "hello", true, null]
const alias = x
x[0] += 2
alias[3] = [10, 20]
print(x)
print(x[1].length, x[3][1])
```

```text
[3, hello, true, [10, 20]]
5 20
```

例如 `[2147483647, 1.5]` 的第一项仍是 `i32`，加一会报溢出。显式声明 `i32[]` 时，每项仍须符合 `i32` 的要求。

默认编译器允许 `[[], "end"]` 和向混合数组写入 `[]`。单独声明空数组时仍需标注元素类型，如 `let queue:i32[] = []`。元素类型一致的数组仍按推断出的类型存储。

### 数组

- `[a, b]` 构造数组，`arr.length` 返回长度。`arr[i]` 从零开始，可读可写，但不会因写到末尾而自动扩容；负索引或越界报 `index out of bounds`。VM 允许有限的整数值浮点索引（包括 `-0.0`），严格 AOT 要求 `i32`。`arr[i] += x` 这类复合赋值只求值一次目标和索引。
- `.push(x)` 追加一个元素并返回新长度；`.pop()` 删除并返回最后一项，空数组调用 `pop()` 会报错。定长数组不能调用这两个方法。使用 `push` / `pop` 之前须通过 `T[]` 类型边界（如声明 `let a: i32[] = []`）。
- VM 和 AOT 都共享数组引用；赋给另一个变量或作为参数传入不会复制数组。`==` 检查是否为同一个数组而非逐项比较。VM 拒绝产生循环引用的写入；数组通过类型边界后，元素类型及定长/动态约束保存在数组上，所有别名共用。边界校验失败不会部分提交约束或转换。

```typescript
const 固定: [i32; 2] = [10, 20];
固定[0] += 2;
print(固定[0], 固定.length); // 12 2
const 队列: i32[] = [1];
let 别名 = 队列;
print(队列.push(2));        // 2
print(别名.pop());          // 2
print(队列.length);         // 1
```

### 字符串

- `s.length`、`s[i]`、`s.slice(start, end)` 和 `s.indexOf(sub)` 都以 Unicode **标量值**计数，不按 UTF-8 字节、JavaScript 的 UTF-16 码元或视觉上的字符簇计数。
- 开发版会记住最近访问的标量位置。对同一字符串连续正序或倒序读取 `s[i]`，遍历总耗时为 O(n)。随机跳转仍可能扫描多个标量。只需逐个读取时，也可以写 `for ch in s { print(ch) }`。
- `s[i]` 返回一个标量值组成的字符串，越界报错，不可写入。`s.slice(start, end)` 返回从 `start` 到 `end`（不含 `end`）的子串，两个参数都必填，要求 `0 <= start <= end <= s.length`，不接受负索引，也不截断越界端点。索引和切片端点在 VM 中可用有限的整数值浮点数，在 AOT 中须用 `i32`。
- `s.indexOf(sub)` 查找首次出现的位置，未找到返回 `-1`，查找空串返回 `0`。`.length`、`push` 返回的新长度及 `indexOf` 的结果都是 `i32`。
- **从 v0.1.3 迁移**：字符串 `+` 和 `+=` 都要求两侧是字符串。将 `"总计：" + n` 改成 `"总计：" + String(n)` 或 `` `总计：${n}` ``。`String(value)` 接收一个参数，按 `print` 的显示形式转换；同名用户声明优先。
- 反引号模板可跨行，`${表达式}` 从左到右各执行并格式化一次，可嵌套模板。用 `\${` 写出字面量 `${`，反引号前加反斜线可转义。

```typescript
const s: string = "甲🙂乙";
print(s.length, s[1], s.slice(1, 3), s.indexOf("乙")); // 3 🙂 🙂乙 2
print((s.slice(0, 1) + "🙂") == "甲🙂");              // true
```

## 6. class、结构体、对象与多文件模块

### `class`：声明字段并自动生成构造入口

```typescript
class User(name: string, age: i32 = 18, active: bool = true)
const user: User = User("张三", active: false)
const alias = user
alias.age++
print(user.name, user.age, user.active, alias == user) // 张三 19 false true
```

- `class` 和名称写在同一行，只能在顶层声明。`class` 仍可作普通标识符。类名同时代表名义类型和构造入口，不能再声明同名函数或变量。直接调用 `User(...)`，不需要 `new`。
- 没有父类时，字段顺序就是构造参数顺序，沿用函数的默认值和命名调用规则。每次构造返回新实例，字段集合固定。VM 允许省略字段类型，例如 `class Point(x = 0, y = 0)`；默认值不会锁定字段类型。严格 AOT 目前要求所有字段显式标注受支持的类型。
- 对象共享引用、字段写入、解构、循环引用检查与 `struct` 一致。也可用 `User { name: "甲", age: 21, active: true }`，这种写法必须给全字段，不计算构造默认值。方法不属于字段，不参与记录构造、打印或解构。

### 泛型类（开发版）

在同一文件中，先声明类和一个类型参数，再调用构造入口。以下示例需要 v0.4.0 或更新版本。

```jx
class Stack<T>(items: T[]) {
    add(value: T): i32 => items.push(value)
    take(): T => items.pop()
}

const pages = Stack([3, 7])
const saved: Stack<i32> = Stack<i32>([])
const edits = Stack(["insert", "delete"])
saved.add(pages.take())
print(pages.take(), saved.take(), edits.take()) // 3 7 delete
```

| 写法 | 结果 |
| --- | --- |
| `Stack([3, 7])` | 从同类型字面量推断出 `Stack<i32>` |
| `Stack<i32>([])` | 显式指定空栈的元素类型。类型标注和赋值符之间留空格，避免写成 `>=` |
| `Stack([])` | 无法推断。即使变量有类型标注，也要在构造调用上提供类型 |
| `Stack([3, "x"])` | 在冲突的字符串处报错，程序不会执行 |
| `Stack<i64>([3])` | 根据显式类型将整数加宽到 `i64` |

类型参数可取 `i32`、`i64`、`f64`、`bool`、`string`。构造时从 `T` 的字面量或 `T[]` 数组中的字面量推断。若只有变量或调用结果，请显式指定类型。

同一类的不同类型实参产生不同的名义类型。`Stack<i32>` 和 `Stack<string>` 不能互换。相同类型的两次构造各自创建对象，传入同一数组时遵循现有的引用共享规则。

用户定义的模板仅在当前模块生效，暂不支持导出、继承、组件组合或嵌套泛型。在 REPL 里要把声明和使用写在同一次输入中。

请避开与模板同名的参数、局部变量、字段和方法。若导入的父类或组件也提供同名成员，调用处会报冲突。可改用不同的模板名。

`jx check` 能检查直接构造的泛型实例。例如 `const s: Stack<i32> = Stack(["x"])` 会在构造处报错，指出期望 `Stack<i32>`、实际为 `Stack<string>`。

通过变量或函数返回值赋值时，仍需运行或构建程序来验证类型。完整示例见 [generic_stack.jx](../examples/generic_stack.jx)。

后端沿用普通类的类型限制。VM 和默认 Linux x86-64 后端支持上例的 `Stack<f64>` 浮点数组字段，也支持类中单个 `f64` 字段，如 `class Point(x: f64, y: f64)`。Rust 严格 AOT 暂不支持这两种浮点签名。

### 实例方法、`this` 与链式调用

```typescript
class Counter(value: i32 = 0) {
    set(value: i32) {
        this.value = value
        return this
    }
    add(n: i32 = 1) {
        value += n
        return this
    }
    double() => add(value)
    get() => value
}
const counter = Counter()
const same = counter.set(20).add().double()
print(same == counter, counter.get()) // true 42
print(Counter(1).add(n: 2).get())     // 3
```

- 方法直接写在类体里，不加 `fn`。可用 `=>` 表达式体或 `{ … }` 块体。方法名不能重复，也不能和字段同名。无构造参数时可以写 `class Empty` 或 `class Empty { … }`，构造调用仍写 `Empty()`。
- 类体的左花括号与类名或构造参数列表的右括号写在同一行。换行后的独立块仍是普通语句块。在 REPL 中输入 `class Counter(value = 0) {` 后可分行输入方法。
- `this` 隐式指向当前实例，不能在方法内声明或重新赋值。无歧义时可直接访问字段或调用同类方法，包括后面声明的方法。参数和局部变量优先；如 `set(value)` 中的 `value` 是参数，`this.value` 才是字段。没有 `self` 别名。方法必须调用，不能当作字段读取或写入；字段不能当作函数调用。
- 先求值接收者一次，再按源码顺序计算显式实参。方法支持默认值、命名参数和嵌套参数解构；数组与字符串的内置方法仍只接受位置参数。通过导入别名调用时，方法仍使用定义模块的全局变量。
- `return this` 返回原实例，不创建副本。无返回值的方法在 VM 和 Linux x86-64 独立 ELF 中返回 `null`。Rust 严格 AOT 仅支持把这类方法作为独立语句调用，不能把结果用作值。严格 AOT 仍要求显式标注字段，方法的参数与返回类型可以按调用点推断。

### 类的二元算术运算符

```jx
class Vec(x: i32, y: i32) {
    operator +(rhs: Vec): Vec => Vec(x + rhs.x, y + rhs.y)
    operator *(k: i32): Vec => Vec(x * k, y * k)
}
const v = Vec(1, 2) + Vec(3, 4) * 2
print(v.x, v.y) // 7 10
```

- 只允许 `+ - * / %`。每个符号在一个类里只能声明一次，接收一个必选参数，所有路径都要返回值。可以继承和 `override`。`operator()` 与 `add()` 都只是普通方法。
- 优先级不变。上例先构造左边的向量，再计算右边的乘法，最后调用左边的加法。两侧从左到右各求值一次；不交换参数，不按右侧类型寻找其他实现。
- `==`、`!=` 和 `switch` 仍做严格比较，类实例比较身份。复合赋值、`++`、`--`、一元负号不调用重载。要用重载更新变量，写 `v = v + rhs`（`v` 须为 `let`）。
- 重载可以有副作用。禁止方法调用的借用区间和封闭借用公式只允许内置算术。严格 AOT 可编译符合其类型限制的重载，包括 `operator /`；内置浮点除法仍不支持。标量 JIT 不编译对象运算，自研 ELF 不支持类。
- 类实例在左侧时，`< <= > >=` 依次求值两个操作数，只调用一次左侧的 `compareTo(rhs)`，将 `i32` 结果与零比较。负数、零、正数分别表示小于、同序、大于；不交换实参。
- `compareTo` 缺失或返回值不是 `i32` 时见 `JX2011`。同序不代表同一实例；`equals` 是普通方法，见 [`equals` 保持普通方法](language-choices.md#equals-保持普通方法)。另见 [ordering.jx](../examples/ordering.jx)。
- `JX2007`：左侧缺少方法。`JX2008`：重载声明不合法。`JX2009`：当前操作只允许内置算术。`JX2010`：右操作数不符合参数类型。方法体内出错则直接指向出错的表达式。

### 单继承、方法重写和 `super`

```typescript
class Animal(name: string, age: i32 = 1) {
    speak() => "动物叫声"
    describe() => `${name}（${age} 岁）：${speak()}`
    birthday() { age++; return this }
}
class Dog(breed: string) : Animal {
    override speak() => "汪汪"
    original() => super.speak()
}
class Puppy(name: string) : Dog(name, breed: "田园犬", age: 0)

const dog = Dog("旺财", "金毛")
const puppy = Puppy("小白")
print(dog.describe(), dog.original()) // 旺财（1 岁）：汪汪 动物叫声
print(puppy.birthday().describe(), puppy.breed) // 小白（1 岁）：汪汪 田园犬
```

- `: Animal` 自动继承构造参数。顺序是**父类必选、子类必选、父类默认、子类默认**，各组内保持声明顺序。上例相当于 `Dog(name: string, breed: string, age: i32 = 1)`，也可写 `Dog("旺财", age: 3, breed: "金毛")`。实际传入的表达式按调用处顺序求值一次，省略的默认值保留定义模块的绑定。
- `: Animal(...)` 显式传参，子类只接受自己列出的参数；`: Animal()` 表示调用无实参的父类构造入口，不是自动继承。`class Young(name: string, age: i32 = 3) : Animal(name, age)` 直接转发同名参数，只有一份 `age`，不会改变 `Animal` 的默认值。除此之外不允许重复声明继承字段。全字段字面量须提供所有继承字段，不执行构造默认值。
- 同名方法会重写父类实现。`override` 可省略，写出时必须找到对应父类方法。重写要保留参数名、数量、必选与默认的位置，不能更改已标注的参数和返回类型；省略标注时沿用父类的显式约束。静态可见的冲突在链接或构建时报告，VM 在调用和返回时检查类型。
- `super.speak()` 从**声明当前方法的类**的直接父类开始查找，仍操作当前实例。普通方法调用则按实际对象选择实现。上例中，`describe()` 在 `Animal` 中声明，调用 `speak()` 时仍会使用 `Dog` 的实现。继承链最多 64 个类，禁止继承环、继承普通 `struct` 或声明多个父类。
- 父类类型的参数可传入子类实例。父类数组也可以同时保存多个子类。手写构造函数尚未实现。

### 接口与多态

```typescript
interface Speaker {
    speak(): string
}
interface Named {
    label(): string
}
class Dog(name: string) : Speaker, Named {
    speak() => "汪汪"
    label() => name
}
class Cat : Speaker {
    speak() => "喵喵"
}
fn greet(who: Speaker) => who.speak()

const dog = Dog("旺财")
print(dog.label(), greet(dog)) // 旺财 汪汪
let group: Speaker[] = [dog, Cat()]
for member in group {
    print(greet(member)) // 依次输出 汪汪、喵喵
}
```

- `interface` 只声明方法签名，不写 `fn` 或方法体。当前接口方法需要为每个普通必选参数和返回值写明类型，不接受默认值和解构。实现类可省略重复的类型标注；比如接口写 `sample(x: i32): i32`，实现可写 `sample(x) => x + 1`。参数名也要匹配，以支持 `sample(x: 2)`。
- 用 `:` 显式列出接口，可与单继承一起使用，如 `class Dog : Animal, Speaker, Named`。父类的接口和方法会被继承。多个接口可以要求同名同签名的方法；签名冲突、缺少实现或把字段当成方法都会报错。只实现接口不需要 `override`，该标记专用于重写父类方法。
- 接口不是构造器，不能写 `Speaker()` 或 `Speaker {}`。即使方法完全相同，未声明实现 `Speaker` 的类也不能当作 `Speaker` 使用。不同模块分别声明的同名接口也是不同类型，导入别名则保留原来的身份。
- 把实例放入接口或父类变量时不会复制对象。通过不同引用修改的仍是同一实例。需要装入多种类时，一开始就标注 `Speaker[]` 或 `[Speaker; 2]`；已经约束成 `Dog[]` 的数组不能当作 `Speaker[]` 使用，否则原数组就可能被写入 `Cat`。
- VM 按实际对象选择方法。严格 AOT 在能确定目标时生成直接调用；无法确定具体类但已知接口或父类时，原生程序在运行时选择实现，不调用 VM。跨类型分支建议显式标注共同的接口或父类。

### Lambda 表达式（开发版）

Lambda 可以直接赋给变量、作为参数传入或从函数返回。单个无类型参数可以省略括号。零个参数、多个参数或带类型的参数需要括号。参数列表和 `=>` 放在同一行。

```jx
fn apply(f, x) => f(x)
const twice = x => x * 2
const sum = (a, b) => a + b
const answer = () => 42
const abs = (x: i32) => {
    if x < 0 { return -x }
    return x
}
print(apply(twice, 3), sum(4, 5), answer(), abs(-2)) // 6 9 42 2
print((n => n + 1)(6)) // 7
```

表达式体自动返回。Lambda 的 `=> {` 开始语句块，所有正常结束的路径都要返回值。返回对象可写 `x => ({x: x + 1})`。

下面的两个计数器各自捕获一个参数。把计数器赋给另一个变量后，两者共享同一份状态。

```jx
fn counter(n) => delta => { n += delta; return n }
const a = counter(10)
const same = a
const b = counter(0)
print(a(1), same(2), b(4)) // 11 13 4
```

可以写 `f(x)` 或 `f.call(x)`。从数组、字段或无法推断返回类型的函数取出回调时，使用 `.call(x)`。需要显式接口签名时，使用下节的 `fn Step`。

严格 AOT 可从工厂调用和局部初始化推断捕获变量的类型。上面的两个计数器都用 `i32`。同一个 Lambda 捕获的每个变量都要保持一种类型，包括不同工厂调用和后续赋值。

例如同时调用 `counter(0)` 和 `counter(i64(0))` 时，严格 AOT 会报告捕获类型不一致。需要统一为宽整数时，可显式写成 `fn counter(n: i64) => delta => { n += delta; return n }`。

箭头函数可以返回另一个箭头函数。下面的 `twice` 和 `thrice` 共享同一个 `total`，各自保留不同的 `step`。再次调用 `counter` 会创建独立的计数器。

```jx
const counter = total => step => n => {
    total += step * n
    return total
}
const scale = counter(1)
const twice = scale(2)
const thrice = scale(3)
print(twice(4), thrice(5)) // 9 24
print(counter(1)(2)(4))    // 9
```

内层参数与外层同名时，优先读取内层参数。跨层捕获的 `const` 仍不能重新赋值。

生产版 AOT 支持用下标选择数组中的不同箭头函数。用 `.call` 调用时，每个函数保留自己的捕获环境。下面的两个函数共享同一次调用创建的 `total`。

```jx
const make = (n: i32) => {
    let total: i32 = n
    const add = (k: i32) => { total += k; return total }
    const sub = (k: i32) => { total -= k; return total }
    return [add, sub]
}
const fs = make(5)
print(fs[0].call(2), fs[1].call(1)) // 7 6
```

使用这种调用方式时，数组字面量须全部由箭头函数组成。每个候选函数都要能接收本次调用的全部实参，参数个数和对应的类型须一致。

位置实参按位置绑定，具名实参按名称绑定。不同函数可以用不同的顺序声明具名参数。实参仍按调用处的书写顺序各求值一次。

```jx
const describe = [
    (x, y) => x - y,
    (y, x) => "sum" + String(x + y)
]
for i in 0..2 {
    print(describe[i].call(y: 3, x: 5)) // 依次输出 2 和 sum8
}
```

返回类型可以不同。生产版 AOT 支持在同一个调用点混合返回 `i32`、`i64`、浮点数、布尔值、字符串、数组、记录和动态对象。实际返回值保留原有类型和整数溢出行为。

下面两个函数返回的数组长度和元素类型都不同。下标按选中数组的实际长度检查，给别名写入新值也会改变原数组。

```jx
const makeRow = [x => [x, x + 1], x => ["a", String(x), "c"]]
for i in 0..2 {
    const row = makeRow[i].call(7)
    const alias = row
    alias[0] = row[1]
    print(row) // 依次输出 [8, 8] 和 [7, 7, c]
}
```

混合返回值仍受资源生命周期限制。缓冲区、租约、任务槽以及持有租约的闭包不能和普通值混合返回。需要转交这些资源时，应让各候选函数返回同一种类型。

通过别名替换元素会改变原数组的调用目标。两个独立创建的数组即使初始元素相同，也可以分别修改。写入数字等非函数值后，生产版仍支持读写该混合数组，但无法保证其元素可调用。

用 `const saved = fs[i]` 保存的是当时取出的函数。即使随后覆盖该元素，`saved` 仍能访问原来的捕获值。下面的内层作用域结束时，只有 `saved` 持有的读租约随之释放。

```jx
import {buffer, borrowRead, read, tryClose} from "std.resource"
fn callbacks(b, d) {
    const r = borrowRead(b)
    const s = borrowRead(d)
    return [x => read(r, 0) + x, x => read(s, 0) + 2 * x]
}
const b = buffer(1)
const d = buffer(1)
{
    const fs = callbacks(b, d)
    {
        const saved = fs[0]
        fs[0] = fs[1]
        print(saved.call(3), fs[0].call(3), tryClose(b)) // 3 6 false
    }
    print(tryClose(b), tryClose(d)) // true false
}
print(tryClose(d)) // true
```

也可以用 `const [first] = callbacks(e, f)` 只保留第一个回调。若第二个回调独占一份租约，这份租约会立即释放。把 `first` 写进外层数组后，它持有的租约会继续有效。

```jx
import {buffer, borrowRead, read, tryClose} from "std.resource"
fn callbacks(b, d) {
    const r = borrowRead(b)
    const s = borrowRead(d)
    return [x => read(r, 0) + x, x => read(s, 0) + 2 * x]
}
const b = buffer(1)
const d = buffer(1)
const e = buffer(1)
const f = buffer(1)
{
    const fs = callbacks(b, d)
    {
        const [first] = callbacks(e, f)
        fs[1] = first
        print(tryClose(d), tryClose(e), tryClose(f)) // true false true
    }
    print(fs[1].call(4), tryClose(e)) // 4 false
}
print(tryClose(b), tryClose(e)) // true true
```

解构时，`...tail` 新建数组，初始元素仍指向原来的回调。改写 `tail[0]` 不会改写原数组或先前取出的 `second`。缺少元素时，默认项可以创建捕获外层变量的箭头函数。

```jx
fn demo() {
    let delta = 1
    const fs = [x => x + 1, x => x * 2]
    const [first, ...tail] = fs
    const [second, missing = x => x + delta] = tail
    tail[0] = first
    delta = 10
    print(fs[1].call(3), tail[0].call(3)) // 6 4
    print(second.call(3), missing.call(3)) // 6 13
}
demo()
```

局部解构中，后面的默认项可以直接复用前面取出的回调，例如 `const [a, b = a] = fs`。新闭包仍不能捕获局部解构绑定。

嵌套解构可以从多个数组中挑选回调。下面第二个数组只有两个元素，所以 `selected` 使用默认值。传入 `false` 时，只取 `other`，不会访问越界的 `tail[9]`。

```jx
fn make(n) => [x => x + n, x => x * n]
fn pick(flag, i) {
    const [[first, ...tail], [other, second, selected = flag ? tail[i] : other]] =
        [make(2), make(10)]
    return selected
}
print(pick(false, 9).call(3)) // 13
print(pick(true, 0).call(3))  // 6
```

也可以用条件表达式选择要解构的数组。给已有变量赋值时，先读取所有元素和默认值，再依次写入。下面的 `saved` 仍指向第一次取出的回调。

```jx
fn make(n) => [x => x + n, x => x * n]
fn demo(flag) {
    let [a, b] = make(2)
    const saved = a;
    [a, b] = flag ? make(4) : make(5);
    [a, b] = [b, a]
    print(saved.call(3), a.call(3), b.call(3))
}
demo(true)  // 5 12 7
demo(false) // 5 15 8
```

在分支里替换回调时，先前保存的别名仍可用原参数名调用。下面的 `alias` 始终接受 `x`。分支后的 `f` 可能接受 `x` 或 `y`，这里按位置传参。

```jx
fn run(flag) {
    let f = x => x + 1
    const alias = f
    if flag { f = y => y * 2 }
    print(alias.call(x: 3), f.call(3))
}
run(true)  // 4 6
run(false) // 4 4
```

Lambda 参数须为普通必选参数，调用时不能用 `...` 展开实参。嵌套仅限箭头函数。类体和函数参数默认值中不能定义闭包。可直接运行[完整示例](../examples/lambdas.jx)。

### 函数值与闭包（开发版）

在当前文件声明一个只含 `call` 方法的接口，用它约定回调的参数和返回类型。以下示例需要从开发版源码构建的 `jx`。

```jx
interface Step {
    call(n: i32): i32
}

fn counter(start: i32): Step {
    return fn Step(n) {
        start += n
        return start
    }
}

fn apply(f: Step, n: i32): i32 => f(n)
fn double(x: i32): i32 => x * 2

const add = counter(10)
const alias = add
const twice = fn Step from double
print(add(2), apply(alias, 3), twice(4)) // 12 15 8
```

`counter` 返回后，`add` 和 `alias` 仍能修改同一个 `start`。再次调用 `counter(10)` 会创建新的计数器。两个闭包共享一份可变状态的写法见[账户示例](../examples/closures.jx)。

| 写法 | 规则 |
| --- | --- |
| `fn Step(n) => n + 1` | 表达式结果直接返回。参数名要与接口一致，参数和返回类型可省略 |
| `fn Step(n) { … }` | 每条路径都要返回值。`break` 和 `continue` 只能用于闭包内部的循环或分支 |
| `fn Step from double` | 引用同文件的具名函数。参数类型、顺序和返回类型要匹配。目标函数名不能与接口参数同名 |
| `f(n: 3)` | 普通函数体或模块代码中，能确定本地回调接口的变量或参数可以直接调用 |
| `obj.handler.call(3)` | 字段、数组元素、导入的回调和动态值用 `.call(...)`。跨模块调用保留定义模块的全局绑定 |

闭包捕获创建时已初始化的局部变量。修改 `let` 或函数参数会影响共享它的所有闭包。捕获 `const` 仍禁止重新赋值，引用指向的对象遵循原有共享规则。

最后一个引用释放后，捕获的状态随之释放。形成循环引用的写入会被拒绝。打印回调只显示接口，例如 `fn Step {}`。

显式接口闭包不能与其他闭包嵌套，不能在类方法或参数默认值中定义，也不能捕获解构绑定。闭包参数必须是普通必选参数。闭包和局部借用不能出现在同一函数中。

两个 AOT 后端沿用各自的记录布局限制。要编译成独立程序，请给捕获的局部变量和外层函数参数标明类型。后台任务仍只接受既有的封闭标量函数。

### 普通组合与自动组合

要让外部直接操作组件，用普通字段 `class Car(engine: Engine)`，由调用方传入实例，写 `car.engine.start()`。只想公开组件的方法，用 `...Engine`，由外层类创建和管理组件，外部写 `car.start()`。

```typescript
class Engine(power: i32) {
    start() => `启动 ${power} kW`
}
class GPS { navigate() => "开始导航" }
class Car(power: i32, ...Engine(power) as front, ...Engine(150) as rear, ...GPS) {
    start() => front.start()
    startRear() => rear.start()
}
const car = Car(200)
print(car.start(), car.startRear()) // 启动 200 kW 启动 150 kW
print(car.navigate())              // 开始导航
```

- `...GPS` 等价于 `...GPS()`。组件必须是类，不占用外层构造参数。可以用位置参数或命名参数，例如 `...Engine(power: 200)`，也可以引用前面声明的构造参数。外层构造参数绑定后，先构造父类，再按书写顺序分别创建组件。每个外层实例都有自己的组件。
- 同一类型多次组合时，每个组件都要用 `as` 指定不同别名。多个组件或父类与组件提供同名方法时，必须在外层类显式定义该方法。上例的 `start()` 选择前发动机；`navigate()` 没有冲突，自动转发给 GPS。
- 组件名或别名只能在声明它的类内部访问。可写 `front.power` 或 `this.front.power`，不能直接替换 `front`。外部不能读取 `car.front`，打印及解构也不会公开组件。含自动组件的类（包括继承而来的组件）必须使用构造调用，不能用全字段字面量绕过初始化。
- 转发方法中的 `this` 是组件实例，`return this` 返回组件本身。转发保留原方法的默认值、命名参数和定义模块。组合不等于继承：`Car` 不能因此当作 `Engine`。需要通过接口使用时，外层类须显式声明实现该接口，转发的方法可满足其签名。
- 继承和自动组合构成的依赖链不能成环，单条路径最多 64 个类。普通字段不自动构造，不计入这条路径。

### JX 结构体（VM 与严格 AOT 均支持）

- 在顶层使用 `struct 名称 { 字段: 类型, ... }` 声明具名结构体，函数也可使用 `fn` 替代 `function`。
- 使用 `名称 { 字段: 表达式, ... }` 构造实例。若字段与变量同名，`Point { x, y }` 即 `Point { x: x, y: y }`。可混用简写与显式字段，始终按**源码书写顺序**求值；缺失、重复或未知字段会报错。
- 结构体采用**共享引用语义**：`const` 禁止重新绑定变量，但允许修改字段（如 `p.x += 1`）；`==` 比较引用身份而非逐字段内容；混合结构体与数组的写入同样拒绝循环引用，并支持深层迭代格式化与释放。

```typescript
struct Point { x: i32, y: i32 }
const p: Point = Point { y: 2, x: 1 };
p.x += 9;
print(p.x, p.y); // 10 2
```

### 动态对象字面量（VM 与 Linux x86-64 独立 ELF）

独立 ELF 按插入顺序显示字段，覆盖已有字段不改变顺序。复合赋值先保存接收者与旧值，再计算右侧表达式。成环的写入会报错，原值保留。

独立 ELF 读取动态属性时按当前值选择操作。不同对象的同名属性可以保存不同宽度的数组或不同类型的记录。属性从数组变为字符串后，长度和索引按 Unicode 标量计算。

```jx
const a = { x: [10, 20, 30] }
const b = { x: [1.5] }
a.x[0] += 1
b.x[0] += 0.25
print(a.x[0], b.x[0]) // 11 1.75
a.x = "中文"
print(a.x.length, a.x[1]) // 2 文
```

独立 ELF 的数组仍使用固定的元素类型。若要将上例中的整数数组换成浮点数组，可写 `a.x = [0.25]`。向原整数数组直接写入 `0.25` 会报错。

例如 `const o = { xs: [i64(1)] }` 只推断了存储类型。在独立 ELF 中，`o.xs[0] = -1` 会在运行时报错。可写入 `i64(-1)`，或先声明 `const xs: [i64; 1] = [1]` 再用 `{ xs }`。显式约束对所有别名生效。

- 支持 `{ k: v, ... }`（标识符键）创建动态对象，允许嵌套对象与数组、读取不存在的属性返回 `null`、动态新增或修改属性及复合赋值。同一个 `.jx` 文件中可以同时使用动态对象和 `struct`。

用带默认参数的普通函数构造对象，无需 `class` 或 `new`：

```javascript
function user(name, active = true) { return { name, active }; }
const { name: label, active } = user("小明");
print(`${label}：${active}`); // 小明：true
```

### 数组和动态对象展开

在字面量里用 `...` 将已有数组的元素或动态对象的属性复制到新容器中。

```javascript
const ports = [80, 443]
const all = [0, ...ports, 8080]
print(all) // [0, 80, 443, 8080]

const config = { port: 80, debug: false }
const local = { ...config, port: 8080 }
print(JSON.stringify(local)) // {"port":8080,"debug":false}
```

每个表达式从左到右求值一次，展开时立即复制当前各项。后续表达式对来源的顶层改写不会影响已复制的值。嵌套数组和对象仍共享引用。

| 写法 | 结果 |
| --- | --- |
| `[...a, 0, ...b]` | 依次放入 `a` 的元素、`0` 和 `b` 的元素。空数组不增加元素 |
| `{...a, ...b}` | 同名键由 `b` 覆盖，键的位置由首次插入决定。`null` 也会覆盖旧值 |
| `{x: 1, ...a, x: 3}` | 最后一个 `x` 生效。没有展开项隔开的重复显式键仍会报错 |
| `const xs: [i32; 3] = [0, ...ports]` | 所有项展开后检查实际长度。`i32[]` 结果可继续调用 `push`、`pop` |

数组展开只接受数组。对象展开只接受动态对象，包括 `JSON.parse` 返回的对象。展开不匹配的值会报错，后续表达式不会执行，也不会把部分结果赋给目标。

展开和[解构剩余项](#解构默认值和剩余项)可以配合使用，见[可运行示例](../examples/literal_spread.jx)。本阶段支持 VM、默认 Linux x86-64 ELF、自举字节码和自举 ELF。

函数调用也可以展开数组，见[函数剩余参数和调用展开](#函数剩余参数和调用展开)。

### 数组和对象解构

对象和结构体按字段名取值，数组按位置取值。`const` / `let` 声明新变量；省略声明关键字则写入已有变量，对象解构赋值需要外层括号。冒号右边是本地名字，不是类型。

```typescript
struct Pair { x: i32, y: i32 }
fn pair(x: i32 = 0, y: i32 = x): Pair { return Pair { x, y }; }
const { x, y: second } = pair(7);
let [a, b] = [1, 2];
[a, b] = [b, a];
print(x, second, a, b); // 7 7 2 1
({ x: a, y: b } = pair(3, 4));
print(a, b); // 3 4
```

- 右侧表达式只执行一次，先读出所需值再按顺序写入。解构得到的是当时的值，不是实时绑定；若该值本身是容器，仍共享引用。写入仍受 `const`、只读导入和类型检查约束。
- 数组越界会报错；动态对象缺失属性返回 `null`，结构体缺失字段报错。相同模式也可用于 `for in` 元素和函数必选位置参数。
- 函数参数的类型写在整个模式之后。调用时按位置传入一个完整值，不能把内部绑定名当成命名参数。显式实参求值并通过参数检查后，按顺序解构，再计算后续省略的默认值。解构出的名字可用于这些默认表达式。VM 可省略模式类型，严格 AOT 也能从实参推断数组或具名类型。

```typescript
class Point2D(x: i32, y: i32)
fn score({x: left, y}: Point2D, [a, b]: [i32; 2], extra: i32 = left): i32 =>
    left * a + y * b + extra
print(score(Point2D(2, 3), [4, 5]))           // 25
print(score(Point2D(2, 3), [4, 5], extra: 1)) // 24
```

在 VM 和生产版中，若 `make()` 返回含两份独立租约的临时数组，局部声明 `const [a] = make()` 只保留第一份租约。若另有变量持有原数组，第二份租约仍由它持有。

函数参数解构会在调用期间保留传入的数组。例如 `fn consume([a]) { ... }` 只绑定第一项，但调用 `consume(make())` 时，第二份租约也会保留到函数退出。

#### 嵌套解构

数组和对象模式可以相互嵌套。`user: {name: who}` 取出 `user.name`，将它绑定为 `who`。`[first, [x, y]]` 取出第一项，并从第二项继续读取两个值。

```jx
const data = {user: {name: "Ada"}, values: [7, [3, 4]]}
const {user: {name: who}, values: [first, [x, y]], missing} = data
print(who, first, x + y, missing)

let a = 0
let b = 0
let c = 0
try { [a, [b, c]] = [1, [2]] } catch (e) { print(e) }
print(a, b, c)
```

```text
Ada 7 7 null
index out of bounds
0 0 0
```

每层从左到右读取，遇到子模式就先读完它。右侧只求值一次，任一读取失败时都不会开始写入。动态对象缺少字段时得到 `null`，若还要对它继续解构，则会报类型错误。

空模式 `{}` 和 `[]` 也会检查来源。字符串或数组都有 `length`，但不能用对象模式 `{length}` 读取。结构体按声明的字段取值。Rust 参考后端要求静态数组和具名结构体。

解构最多嵌套 64 层，写入目标为简单变量。暂不支持直接导出解构声明、`class` 字段模式及传统 `for (...)` 头部解构。

[完整示例](../examples/nested_patterns.jx)用同一组订单演示形参、循环和已有变量赋值。

#### 解构默认值和剩余项

```typescript
const { old: label = "new", ...other } = { old: null, id: 42 }
const [first = 7, next = first + 1, ...tail] = []
print(label, JSON.stringify(other)) // null {"id":42}
print(first, next, tail.length)      // 7 8 0
```

仅当动态对象缺少键或数组没有该位置时才计算默认表达式，每次缺失只求值一次。显式 `null`、`false`、`0` 和空字符串都会保留。

声明和形参按从左到右的顺序绑定。后面的默认表达式可读取前面的名字。读取尚未初始化的局部名字会报错，即使外层有同名变量。

对已有变量赋值时，全部读取和默认表达式都成功后才开始写入，默认表达式可读到目标原值。

| 写法 | 行为 |
| --- | --- |
| `[a, ...tail]` | 按下标顺序收集剩余元素。没有剩余元素时得到 `[]` |
| `{old: x, ...rest}` | 按键的插入顺序收集动态对象的其余属性。排除原键 `old`，保留可能存在的 `x` |
| `{items: [n = 7] = []}` | 缺少 `items` 时先用空数组，再取 `7`。若 `items` 为 `null`，数组模式仍会报错 |

`...rest` 必须是本层最后一项，后接一个简单变量名，不能另设默认值。它会创建新容器，内部的数组和对象仍与来源共享引用。

数组剩余项可以按下标改写。它和普通未标注类型的数组一样，直接调用 `push` 或 `pop` 会报错。对象剩余项仅用于动态对象，包含 `JSON.parse` 得到的对象。

声明、赋值、必选位置参数和 `for in` 都可使用这些写法。支持 VM、默认 Linux x86-64 ELF、自举字节码和自举 ELF。Rust 参考后端暂不支持。

运行 `jx run examples/pattern_options.jx` 可查看[带嵌套默认值的示例](../examples/pattern_options.jx)。

#### 条件赋值后的数组解构

VM 和 Linux x86-64 默认 `jx build` 都可以在运行时判断来源是否为数组。下面的 `[a, b] = value` 只取前两项。数组太短时，`a` 和 `b` 都保留旧值。

```jx
fn unpack(n:i32) {
    let value = "waiting"
    if n == 1 { value = [7] }
    if n == 2 { value = [7, "ready", true] }
    let a = 0
    let b = false
    try { [a, b] = value } catch (e) { print(e) }
    print(a, b)
}
unpack(0)
unpack(1)
unpack(2)
```

```text
array destructuring requires an array
0 false
index out of bounds
0 false
7 ready
```

字符串可以按下标读取，但不能用于数组解构。空模式 `[]` 也会检查来源。读取成功后，写入按目标顺序执行，后一个目标的类型检查失败时，前面已经完成的写入仍然生效。

### 多文件模块（`import` / `export`）

在同一目录创建这两个文件。`geometry.jx` 定义并导出类型、函数和变量：

```typescript
export struct Point { x: i32, y: i32 }
export let created: i32 = 0;

export fn point(x: i32, y: i32): Point {
    created += 1;
    return Point { x: x, y: y };
}
```

`main.jx` 导入它们：

```typescript
import { Point, point, created } from "./geometry";

const p: Point = point(20, 21);
const alias = p;
alias.x += 1;
print(p.x + p.y, created, p == alias); // 42 1 true
```

用 `jx main.jx` 运行，或用 `jx build main.jx -o points` 编译后执行 `./points`。两者都输出 `42 1 true`。`point` 修改的 `created` 在导入方立即可见，但导入方不能给 `created` 重新赋值。

- `import` 和 `export` 只能写在顶层。`import` 在换行或文件末尾可省略分号；同一行还有语句时须用分号隔开。可以导出 `function`、`fn`、`const`、`let`、`struct`、`class` 和 `interface`。`import { User as Member } from "./user"` 同时导入类型与构造入口，可写 `const u: Member = Member("张三")`。别名不改变类型身份；分别声明的类或结构体即使同名也不是同一类型。
- 可写 `import { Point as P, point as make, created as count } from "./geometry";`。`as` 只改变本地名字，类型身份不变，导入仍然只读且实时。不同导入不能占用同一个本地名字。
- 本地文件路径须以 `./` 或 `../` 开头，相对于导入文件的实际目录解析；`-e` 和 REPL 以启动目录为基准。省略扩展名时只补全 `.jx`。开发版也可显式导入 `.proto`。不允许其他扩展名、裸包名或循环导入。路径解析不是沙箱，`../` 和符号链接可以指向项目外部。
- 依赖先于导入方初始化，按规范化路径去重。多个模块导入同一个文件只初始化一次。REPL 缓存成功加载的模块，改动已加载的文件后需重启会话。

### 内置标准模块

```typescript
import { min, max, isEven, isOdd } from "std.math"
import { isAscii, toUpper, toLower, codeAt, fromCode } from "std.ascii"

print(min(4, 7), max(-3, -5), isEven(0), isOdd(-3)) // 4 -3 true true
print(isAscii("JX"), isAscii("中文"))                // true false
print(toUpper("Jx-42"), toLower("Jx-42"))          // JX-42 jx-42
print(codeAt("JX", 0), fromCode(88))                // 74 X
```

JX 内置数学与文本模块 `std.math`、`std.ascii`、`std.string`、`std.bytes` 以及 `std.time`、`std.random`、`std.compare`、`std.resource` 和 `std.task`。

还内置 `std.fs`、`std.path`、`std.io`、`std.process` 和 `std.os`。所有标准模块都无须安装包或另附源文件。

开发版的 [`std.net`](network.md) 提供 TCP、UDP、地址解析与明文 HTTP/1.1、WebSocket 客户端。在 Linux x86-64 上用 VM 运行。TCP 和 UDP 的等待操作可以挂起当前协程。

支持 `import { min as smaller } from "std.math"`，导入名只读。`./std.math.jx` 等本地文件需要显式路径。未知的 `std.*` 模块直接报错，不搜索文件系统。

`std.string` 和 `std.bytes` 使用内嵌的 JX 函数，支持位置参数和命名参数。开发版另有 `std.collections` 泛型类和 `std.json` 模块。其余标准模块的内置函数只接受位置参数。

- `min(a, b)` 和 `max(a, b)`：两个 `i32` 返回 `i32`。整数中含 `i64` 时返回 `i64`。VM 中任一参数为 `f64` 时结果为 `f64`，即使选中的是整数也一样；任一参数为 `NaN` 时返回 `NaN`。比较正负零时最小值取负零，最大值取正零。严格 AOT 只支持整数版本。
- `isEven(n)` 和 `isOdd(n)`：接收 `i32`，零为偶数，负数也按整除关系判断。不隐式截断浮点数。
- `isAscii(s)`：字符串全部为 ASCII（码值 0–127，包括控制字符）时返回 `true`，空串也成立。遇到非 ASCII 字符返回 `false`。
- `toUpper(s)` 和 `toLower(s)`：只转换 ASCII 英文字母，其他 ASCII 字符保持不变。`codeAt(s, i)` 返回下标 `i` 处的 `i32` 码值，下标为从零开始的 `i32`，越界报错。三个函数都会检查整个字符串，含任何非 ASCII 字符就报错，不做替换或截断。
- `fromCode(n)`：把 0–127 的 `i32` 转为一个字符的字符串，包括 `fromCode(0)`；越界报错。这里使用普通 JX `string`，没有引入以 NUL 结尾的 C 字符串。原有字符串长度、下标、切片和遍历仍按 Unicode 标量处理。

### `std.math` 绝对值、范围限制与浮点运算

以下函数沿用具名导入和位置参数。所有实参按书写顺序各求值一次。[摇杆力度示例](../examples/math.jx)将位移换算成百分比，再按半值取偶规则取整。

```jx
import { abs, clamp, isNaN, isNegativeZero, round, sqrt } from "std.math"
print(abs(-7), clamp(15, 0, 10), sqrt(81))        // 7 10 9
print(round(f64(-1.5)), round(f64(2.5)))          // -2 2
print(isNegativeZero(round(f64(-0.5))))           // true
print(isNaN(sqrt(-1)))                            // true
```

| 函数 | 结果与边界 |
| --- | --- |
| `abs(x)` | 保持输入类型。`i32`、`i64` 的最小负数分别报 `i32 overflow`、`i64 overflow`。浮点负零变为正零，负无穷变为正无穷。 |
| `clamp(x, low, high)` | 小于下界取下界，大于上界取上界，其余返回原值。上下界相等合法。下界大于上界或任一界为 NaN 报 `invalid clamp bounds`。 |

`clamp` 允许 `i32` 与 `i64` 或 `f64` 混用，返回拓宽后的类型。`i64` 与 `f64` 混用需要显式转换。边界有效时，NaN 输入仍为 NaN。正负零与边界相等时保留输入符号。

下表函数接收一个 `f64` 或可精确拓宽的 `i32`。传入 `i64` 前须显式调用 `f64(x)`，较大的整数可能损失精度。

| 函数 | 返回 | 规则 |
| --- | --- | --- |
| `isNaN`、`isInfinite`、`isFinite` | `bool` | 分别判断 NaN、正负无穷、有限值。正负零是有限值。 |
| `isNormal`、`isSubnormal` | `bool` | 分别判断正规数和次正规数。正负零、无穷与 NaN 两项均为假。 |
| `isNegativeZero` | `bool` | 仅负零为真。`print`、`String` 和模板都将正负零显示为 `0`。 |
| `floor`、`ceil`、`trunc` | `f64` | 分别向负无穷、正无穷和零取整。对 `-1.25` 分别得到 `-2`、`-1`、`-1`。 |
| `round` | `f64` | 取最近的整数，恰好一半时取偶数。`-2.5` 和 `-1.5` 都得到 `-2`，`-0.5` 得到负零。 |
| `sqrt` | `f64` | 平方根。负数（含负无穷）和 NaN 返回 NaN，正无穷和两种零保留原值。 |

四种取整操作都保留非有限值。结果为零时保留输入的符号。若要得到整数类型，请对结果再调用 `i32` 或 `i64` 做范围检查。

三角、指数与对数函数也接收 `f64` 或 `i32`，返回 `f64`。除 `atan2(y, x)` 外，每个函数接收一个参数。角度一律用弧度。

| 函数 | 用法 |
| --- | --- |
| `sin`、`cos`、`tan` | 计算正弦、余弦和正切。无穷输入返回 NaN。 |
| `asin`、`acos`、`atan`、`atan2` | 前两项仅接受闭区间 [−1, 1] 内的数值，越界返回 NaN。`atan2` 先传纵坐标，再传横坐标。 |
| `exp`、`exp2`、`expm1` | 分别计算 eˣ、2ˣ、eˣ − 1。最后一项适合接近零的变化量。 |
| `log`、`ln`、`log2`、`log10` | 前两项同为自然对数，后两项的底分别为 2 和 10。两种零返回负无穷，负数返回 NaN。 |
| `log1p` | 计算 ln(1 + x)。在 −1 处返回负无穷，更小的输入返回 NaN。 |

运行 [`examples/elementary.jx`](../examples/elementary.jx) 查看用法。详见[边界行为和误差实测](elementary.md)。

| 执行方式 | 本批支持范围 |
| --- | --- |
| Linux x86-64 VM 和默认 ELF | 支持上表全部函数，可使用 `f64` 字面量和函数签名。 |
| Rust AOT | 支持整数与显式浮点转换的用法，如本节代码。原有的裸浮点字面量、浮点运算与函数签名限制仍适用。 |
| `--jit`、`--jit-hot` | 使用上述模块的示例由 VM 执行，未生成数学函数的 JIT 代码。 |
| Windows x64 与 AArch64 实验目标 | 暂不提供这些标准模块调用。 |

默认 ELF 在调用 `abs`、`clamp` 时按动态对象属性的当前数值类型选择运算。延迟调用需在登记时确定宽度。若宽度仅在运行时可知，请写成 `defer abs(i64(obj.x))` 等显式转换。

### `std.tui` 终端布局与绘图（开发版）

用字符串组合面板和图表，先在普通输出中检查布局。下例生成两个并排的面板和一个进度条。

```jx
import { chart, menu, beside, panel, gauge } from "std.tui"

const modes = menu(["Trend", "Mesh"], 0, 9)
const plot = chart([1, 4, 3, 6, 2], "line", 18, 4)
print(beside(panel("View", modes, 11, 6, true), panel("Signal", plot, 20, 6, false), 1))
print(gauge(0.6, 32))
```

```text
+ View ===+ + Signal ----------+
|> Trend  | |             *    |
|  Mesh   | |    ***    ** **  |
|         | |  **   ****     **|
|         | |**                |
+=========+ +------------------+
[###############----------]  60%
```

在 Linux x86-64 上运行 `jx build examples/tui_snapshot.jx -o snapshot`，再执行 `./snapshot`。默认 ELF 和两种自举后端支持上例的五个函数及 `wireframe`。

运行 [`jx run examples/tui.jx`](../examples/tui.jx) 体验键鼠控制、窗口缩放和三维旋转。也可用 `jx build examples/tui.jx -o dashboard` 生成可交互的 Linux x86-64 程序。

[自举原生版和字节码版](selfhost.md#终端绘图)也能运行同一份交互示例。接口和串口接入条件见[终端界面指南](tui.md)。

### 离线寄存器采集（开发版）

在 VM 中模拟站号 17 的设备，从地址 107 读取三个保持寄存器。下面的请求和响应都在内存中传递。

```jx
import { registerBank, exchange } from "std.device"
import { readHoldingRequest, decodeHoldingResponse } from "std.modbus"
import { logLine } from "std.log"

const device = registerBank(17, 107, [555, 0, 100])
const request = readHoldingRequest(42, 17, 107, 3)
const values = decodeHoldingResponse(request, exchange(device, request))
print(values)
print(logLine("info", "registers.read", 17, values.length))
```

```text
[555, 0, 100]
{"level":"info","event":"registers.read","unit":17,"count":3}
```

要保存并复核这批读数，可使用 `std.db`、`std.compress` 与 `std.crypto`。这三个模块按调用启动系统 Python，详见[快照格式和资源限制](industrial.md)。

### `std.numeric` 数值数组（开发版）

VM、Linux x86-64 默认 `jx build` 和[两种自举后端](selfhost.md#正则与数值计算)都支持数值数组。

用一维数组传递有限的 `f64` 和 `i32`。矩阵按行排列，复数的实部与虚部分开传入。函数读取输入快照，返回独立的结果。

```jx
import { mean, variance, solve, matmul } from "std.numeric"

const samples = [1, 3, 1, 3]
print(mean(samples), variance(samples, 0)) // 2 1
const a = [0, 1, 1, 2]
const x = solve(a, [2, 5])
print(x, matmul(a, x, 2, 2, 1)) // [1, 2] [2, 5]
```

| 入口 | 用途 |
| --- | --- |
| `sum`、`dot`、`mean` | 补偿求和、点积、均值。求和与点积允许空数组，均值要求样本非空。 |
| `variance(x, ddof)`、`stddev(x, ddof)` | 以样本数减去 `ddof` 作分母。总体用 0，样本方差常用 1。 |
| `matmul(a, b, m, k, n)`、`solve(a, b)` | 将 m×k 与 k×n 矩阵相乘，或求方阵方程组的单列解。 |
| `fft(real, imag)`、`ifft(real, imag)` | 返回含 `real`、`imag` 数组的对象，逆变换除以长度。两数组等长，长度在 1 到 65,536 之间。 |
| `trapezoid(x, y)`、`interpolate(x, y, point)` | 对严格递增的采样坐标作梯形积分或区间内线性插值。 |

运行 [`examples/numeric.jx`](../examples/numeric.jx) 核对输出。详见[数值范围、误差与性能对照](numeric.md)。

### `std.regex` 正则表达式（开发版）

可用 VM、Linux x86-64 默认 `jx build` 或[两种自举后端](selfhost.md#正则与数值计算)运行 [`examples/regex.jx`](../examples/regex.jx)。先写模式，再写文本。反斜杠在 JX 字符串里需要转义。

```jx
import { compile, find, replaceAll } from "std.regex"

const ticket = compile("([A-Z]+)-(\\d+)")
const line = "发车🚆 JX-42 和 RX-7"
const m = find(ticket, line)
if m != null { print(m.start, m.end, m.groups[2]) } // 4 9 42
print(replaceAll(ticket, line, "$1#$2")) // 发车🚆 JX#42 和 RX#7
```

`test` 返回布尔值，`find` 未命中时返回 `null`，`findAll` 未命中时返回空数组。`replace` 只改首个匹配，`replaceAll` 改全部非重叠匹配。

返回区间左闭右开，按 Unicode 标量计数。捕获组 0 对应整个匹配。非法模式会报错。详见[语法、空匹配规则和资源上限](regex.md)。

### JSON（开发版）

在 `jx run`、`jx -e` 和 REPL 中直接使用 `JSON.parse(text)`、`JSON.has(obj, key)` 和 `JSON.stringify(value)`。严格 Rust AOT 暂不支持动态 JSON。

开发版 Linux x86-64 的默认 `jx build` 支持这三个方法。生成的 ELF 在运行时解析文本，可直接读取命令行参数和文件内容。

`has` 可以查询动态对象、结构体和类的公开字段。键可以是运行时生成的字符串。

```jx
import {has as exists} from "std.json"
const info = {delay:null}
print(JSON.has(info, "de" + "lay"), exists(info, "note")) // true false
```

独立 ELF 可以将原生后端支持的标量、数组、对象和公开记录编码为紧凑 JSON。对象保持键的插入顺序。生成的字符串可继续参与拼接、索引和文件写入。下例无需在运行时安装 JX。

```sh
jx build examples/json_encode.jx -o report
./report 京都 '东"京'
# {"count":2,"names":["京都","东\"京"],"note":null}
```

[文件读取示例](../examples/json_read.jx)接收一个文件路径，解析 JSON 并输出紧凑文本。输入有语法错误时，程序会向标准错误报告字节偏移，退出码为 1。

```sh
jx build examples/json_read.jx -o json-read
printf '%s\n' '{ "name": "京都", "id": 9007199254740993 }' > station.json
./json-read station.json
# {"name":"京都","id":9007199254740993}
```

以下示例可用 `jx run` 执行，也可以编译为 Linux x86-64 独立程序。

```jx
const info = JSON.parse('{"platform-name":"南口","delay":null}')
print(info["platform-name"], info.delay == null, !JSON.has(info, "note"))
info["platform-name"] = "北口"
print(JSON.stringify(info))
```

第一行输出 `南口 true true`。第二行输出 `{"platform-name":"北口","delay":null}`。缺失字段和显式空值都读作 `null`。序列化只写入已有字段。

`JSON.has(obj, key)` 检查对象自身是否有指定的字符串键。上例中 `JSON.has(info, "delay")` 为 `true`，`JSON.has(info, "note")` 为 `false`。读取缺失的键不会创建字段。

JSON 解析出的动态对象支持字符串下标，适合空键和带空格、连字符的键。普通对象字面量仍使用点号访问字段。

**类型化读取**　直接用普通结构体或结构体数组标注解析结果。字段顺序可以不同。缺少字段、多出字段、类型不符和定长数组长度不符都会报错。类和接口不能作为对象绑定目标。

```jx
struct Stop { name: string, minutes: i32 }
const stops: Stop[] = JSON.parse('[{"minutes":15,"name":"京都"}]')
stops.push(Stop { name: "大阪", minutes: 30 })
print(JSON.stringify(stops))
```

[线路示例](../examples/json.jx)会保留超过 53 位精度的整数标识，并按声明顺序写出嵌套的结构体字段。

```sh
jx build examples/json.jx -o route
./route
```

Linux ELF 需要在解析时直接声明数组类型，例如 `const ids: i64[] = JSON.parse(text)`。未标注类型的数组可按下标读写。需要 `push` 或 `pop` 时，请直接声明为 `T[]`。

类型化绑定在直接调用 `JSON.parse` 时完成。先存入动态对象再赋给结构体变量仍遵循原有的名义类型检查。

也可用 `import { parse, has, stringify } from "std.json"` 导入动态读写函数。需要按结构体布局绑定时，请使用带类型标注的 `JSON.parse`。用户自己声明的同名 `JSON` 优先。

| 输入或操作 | 结果与边界 |
| --- | --- |
| 整数 | 按范围使用 `i32` 或 `i64`，保留超过 53 位精度的整数。超出有符号 64 位范围报错 |
| 小数、指数和 `-0` | 使用 `f64`。保留负零。拒绝非有限值以及非零数下溢到零 |
| 字符串 | 支持 UTF-8、JSON 转义和成对的 UTF-16 代理项。拒绝未转义的控制字符、无效转义和孤立代理项 |
| 对象 | 解码后键名必须唯一。动态对象保留输入顺序，结构体按声明顺序输出 |
| 输出 | 生成紧凑 JSON。拒绝非有限数、资源句柄、闭包和有私有字段的类。标准集合可以先取 `values()` |
| 解析错误 | 报告 JX 调用位置和 JSON 文本从零开始的字节偏移。不回显输入正文 |
| 资源上限 | 输入、转义后的输出各限 16 MiB。容器最多嵌套 64 层。每次最多访问 262,144 个值，含根值。共享子树每次输出都计数 |

独立 ELF 还受可用内存限制。动态对象的键、属性和值各占用堆空间。大型文档可能在达到上述语法上限前报告 `JSON.parse allocation failed`。已知字段类型时，直接绑定普通结构体可减少分配。

### Protobuf（开发版）

JX 从本地 `.proto` 文件导入 proto3 消息。导入路径必须显式写出扩展名。[线路定义](../examples/protobuf/route.proto)和[示例程序](../examples/protobuf/main.jx)可以直接运行。

```sh
jx check examples/protobuf/route.proto
jx run examples/protobuf/main.jx --check-safety
jx build examples/protobuf/main.jx -o route
./route
```

编译器在内存中生成 JX 类型和编解码函数。Linux x86-64 支持 VM、JX ELF 和 Rust 参考后端。编译不调用 `protoc`，独立程序运行时也无需源文件或第三方库。

```jx
import {Route, encodeRoute, decodeRoute} from "./route.proto"
const result = encodeRoute(Route(id: 150))
if result.ok {
    print(result.bytes) // [8, 150, 1]
    const decoded = decodeRoute(result.bytes)
    if decoded.ok { print(decoded.value.id) }
}
```

| 接口 | 约定 |
| --- | --- |
| `Route(...)` | 每条顶层消息生成一个类。字段按声明顺序排列，建议按名称传参。数值默认为零，布尔默认为假，文本和数组默认为空 |
| `encodeRoute(value)` | 返回含 `ok` 和 `bytes: i32[]` 的结果。省略单值默认项，重复数值采用 packed 编码。无效字节、无符号越界或超限返回假和空数组 |
| `decodeRoute(bytes)` | 返回 `ok`、`value`、`offset`。成功时偏移是消息长度。失败时返回默认实例和出错字段起始字节的零基偏移。整体超限或字节越界返回偏移 0 |
| `value.unknownFields` | 未知字段和不匹配的线类型保留原始字节，重新编码时追加在已知字段之后。应原样保留 |
| 重复字段 | 解码兼容 packed 和逐项编码，也接受两者混用。重复出现的单值字段取最后一项 |

| proto3 类型 | JX 类型 |
| --- | --- |
| `int32`、`sint32`、`sfixed32` | `i32` |
| `int64`、`sint64`、`sfixed64` | `i64` |
| `uint32`、`fixed32` | `i64`，编码范围为 0–4294967295 |
| `bool`、`string`、`bytes` | `bool`、UTF-8 字符串、元素为 0–255 的 `i32[]` |
| `repeated T` | 相应的动态数组，暂不支持 `repeated bytes` |

**兼容性检查**使用 `jx check NEW.proto --against OLD.proto`。例如升级线路消息时可以新增字段。删除字段需保留原编号，如 `reserved 4;`。原有保留名称和编号也必须保留。

检查规则偏保守。更换包名、删除消息、字段改名或改号、变更字段类型或重复性均会报错。它不保证位置参数顺序或业务含义不变。

- 每份定义和每条消息分别限制为 65,536 字节。一份定义最多 32 条消息，每条最多 64 个字段。标识符以 ASCII 字母开头，最多 128 个字符。字段名 `unknownFields` 留给编解码器。
- 拒绝截断、溢出的变长整数、非法长度、无效 UTF-8 和不匹配的分组。读取未知旧式分组最多支持 32 层。
- 支持可选包名、顶层消息和 `reserved` 声明。暂不支持跨文件 Schema 引用、嵌套消息、枚举、映射、`optional`、`oneof`、浮点数或无符号 64 位数。
- JX 类型导出、动态 Schema 和反射仍在规划中。

### `std.collections`（开发版）

先导入类，再显式指定类型并用空参数列表构造。每次构造都得到一个独立的空集合。

```jx
import { Map as Counter, Set, Queue, Stack } from "std.collections"

const counts = Counter<string, i32>()
for name in ["梨", "桃", "梨"] {
    counts.set(name, counts.getOr(name, 0) + 1)
}
for name in counts.keys() {
    print(name, counts.get(name))
}
```

程序按首次出现顺序输出 `梨 2` 和 `桃 1`。计数、去重和队列的完整用法见[集合示例](../examples/collections.jx)。

`HashMap` 和 `HashSet` 分别是 `Map` 和 `Set` 的导入别名。两套名字共享类型和实现。原有代码无须修改即可使用哈希索引。

| 类型 | 写入与删除 | 查询与遍历 |
| --- | --- | --- |
| `Map<K, V>` | `set(key, value)` 新增时返回 `true`，覆盖时返回 `false`。用 `delete(key)` 删除 | `has(key)`、`get(key)`、`getOr(key, fallback)`。按插入顺序取 `keys()` 和 `values()` |
| `Set<T>` | `add(value)` 首次加入返回 `true`，重复加入返回 `false`。用 `delete(value)` 删除 | `has(value)` 判断是否存在。`values()` 按插入顺序返回元素 |
| `Queue<T>` | `enqueue(value)` 返回新长度。`dequeue()` 取出队首 | `peek()` 查看队首。`values()` 按先进先出顺序返回元素 |
| `Stack<T>` | `push(value)` 返回新长度。`pop()` 取出栈顶 | `peek()` 查看栈顶。`values()` 按后进先出顺序返回元素 |
| `Vector<T>` | `push(value)` 追加，`pop()` 取出末项。可按位置插入、替换和删除 | `get(index)` 按下标读取。`values()` 按下标递增顺序返回元素 |

五种集合都有 `size()`、`isEmpty()` 和 `clear()`。`clear()` 返回移除的元素数。`delete` 返回是否实际删除了元素。覆盖已有键保留原位置，删除后重新加入会排到末尾。

`keys()` 和 `values()` 返回独立数组。可在遍历这些快照时修改原集合。直接打印集合只显示类型和空花括号。

缺键时 `get` 报越界。空队列或空栈调用 `peek`、`dequeue` 或 `pop` 会报错。若希望返回默认值，可用 `getOr`、`peekOr`、`dequeueOr` 或 `popOr`。默认值实参会在调用前求值。

`Map` 的键和 `Set` 的元素支持 `i32`、`i64`、`bool` 和 `string`。映射的值、队列、栈和动态数组的元素还可用 `f64`。浮点版本支持 VM 和默认 Linux x86-64 后端，Rust 严格 AOT 暂不支持。

不同模块可以用各自的导入别名传递同一类型的集合。REPL 保留成功导入的别名，后续输入可继续使用。

哈希索引按键定位桶，再用 `==` 区分同桶的键。散列均匀时，查询平均为 O(1)，写入和删除平均均摊 O(1)。大量碰撞时最坏为 O(n)。字符串还要按 UTF-8 字节长度计算哈希。

#### Vector 动态数组

普通 `T[]` 已支持下标读写和尾部增删。需要预留容量、按位置插入或选择删除方式时，可用 `Vector<T>`。完整程序见[路线示例](../examples/vector.jx)。

```jx
import { Vector } from "std.collections"

const v = Vector<i32>()
v.reserve(8)
v.push(10)
v.push(30)
v.insert(1, 20)
print(v.size(), v.capacity(), v.values()) // 3 8 [10, 20, 30]
print(v.swapRemove(0), v.values())        // 10 [30, 20]
```

| 方法 | 结果 |
| --- | --- |
| `capacity()`、`reserve(n)` | 返回可用总槽数。`reserve` 至少预留到 n 个槽，已有容量足够时保持原值。预留不改变长度 |
| `clear()`、`shrinkToFit()` | 清空时保留容量。收缩时将容量降到当前长度，返回新容量 |
| `get(i)`、`set(i, x)` | 下标从零开始。读取或替换已有元素，替换返回旧值。耗时 O(1) |
| `push(x)`、`insert(i, x)` | 返回新长度。插入时将原下标 i 及之后的元素右移。允许在 `size()` 处追加 |
| `remove(i)`、`swapRemove(i)` | 都返回被删元素。前者保持顺序，最坏 O(n)。后者用末项填补空位，耗时 O(1) |
| `getOr(i, fallback)`、`popOr(fallback)` | 下标越界或空数组时返回默认值。直接越界访问或对空数组调用 `pop()` 会报错 |

预留槽不能通过下标访问。`capacity()` 表示容器保证可用的槽数，底层分配器可能额外分配空间。预留会逐个初始化新增槽，耗时与新增槽数成正比。

### `std.string` 文本查找、分割与替换

按字面内容匹配，区分大小写，不做 Unicode 规范化。位置和空分隔符都按 Unicode 标量处理。分割和替换从左到右选取互不重叠的匹配。

| 调用（参数均为 `string`） | 结果 | 空模式 |
| --- | --- | --- |
| `find(text, needle)` | `i32`，与 `text.indexOf(needle)` 相同，首次命中的下标或 `-1` | 返回 0 |
| `split(text, separator)` | `string[]`，保留开头、相邻和结尾的空字段 | 每个标量一项，空文本得到 `[]` |
| `replaceAll(text, needle, replacement)` | `string`，替换全部命中，不再搜索新插入的内容 | 在首尾和每两个标量间插入，空文本只插入一次 |

分割会为结果数组和字段申请额外内存。独立 ELF 的文本分配受低地址空间限制。大量不同的字段仍可能耗尽内存，即使原文件符合 `readText` 的读取上限。

```jx
import { find, split, replaceAll } from "std.string"
print(find("甲🙂乙🙂", "乙"))           // 2
print(split("甲🙂🙂乙", "🙂").length)   // 3
print(replaceAll("甲🙂乙", "🙂", "/")) // 甲/乙
```

### `std.bytes` UTF-8 校验与字节序

字节用动态数组 `i32[]` 传递，每项代表 0 到 255。可直接传数组字面量。已有定长数组受原类型约束，准备字节数据时可显式声明 `const bytes: i32[] = [1, 2]`。

`isValidUtf8(bytes)` 返回 `bool`。空数组合法。越界字节、孤立续字节、过长编码、代理项、超过 U+10FFFF 的码点及截断序列都返回 `false`。

后缀 `BE` 表示高位字节在前，`LE` 表示低位字节在前。`offset` 为从零开始的 `i32` 字节下标。读取只检查指定区间，不改变数组。转换每次返回新的动态数组。

| 调用 | 数据范围 | 返回类型 |
| --- | --- | --- |
| `readU16BE(bytes, offset)`、`readU16LE(bytes, offset)` | 读取连续 2 字节 | `i32` |
| `readU32BE(bytes, offset)`、`readU32LE(bytes, offset)` | 读取连续 4 字节 | `i64` |
| `toU16BE(value)`、`toU16LE(value)` | `i32`，0 到 65,535 | `i32[]`，2 项 |
| `toU32BE(value)`、`toU32LE(value)` | `i64`，0 到 4,294,967,295 | `i32[]`，4 项 |
| `readU64BE(bytes, offset)`、`readU64LE(bytes, offset)` | 读取连续 8 字节 | `u64` |
| `toU64BE(value)`、`toU64LE(value)` | `u64` | `i32[]`，8 项 |

字节序函数遇到负偏移或剩余字节不足会报下标越界。无效字节、超出宽度的整数分别触发 `u8`、`u16` 或 `u32` 范围错误。运行时诊断会指向 `std.bytes` 中的检查位置。

```jx
import { isValidUtf8, toU32BE, readU32BE } from "std.bytes"
print(isValidUtf8([0xE7, 0x94, 0xB2]), isValidUtf8([0xC0, 0x80])) // true false
const bytes = toU32BE(2309737967)
print(bytes, readU32BE(bytes, 0)) // [137, 171, 205, 239] 2309737967
```

在 Linux x86-64 可用 VM、默认 JX 后端和 Rust 后端运行[文本与字节示例](../examples/text_bytes.jx)。

### `std.fs` 限长文本读取

在仓库根目录运行 `jx examples/read_text.jx` 可查看[提前返回的示例](../examples/read_text.jx)。Linux x86-64 上的 VM、默认 JX 后端和 Rust 后端均可运行。检查和编译时不读取目标文件。

```jx
import { readText } from "std.fs"
const data, err = readText("examples/read_text.jx", 4096)
if err == null {
    print(data.length)
} else {
    print(err)
}
```

`readText(path, limit)` 同步读取普通文件。相对路径从进程当前工作目录解析，跟随符号链接。成功时 `data` 为字符串，保留换行和 NUL。空文件读取成功，长度为零。

`limit` 按 UTF-8 字节计，`data.length` 按 Unicode 标量计。恰好达到上限时仍可成功。最多多读一个字节判断是否超限，不返回截断文本。

| 失败时的 `err` | 条件（按检查顺序） |
| --- | --- |
| `InvalidLimit` | `i32` 上限小于 0 或大于 16,777,216 字节（16 MiB）。 |
| `InvalidPath` | 路径为空、含 NUL 或超过 4095 个 UTF-8 字节。 |
| `NotFound` | 路径不存在，或中间分量不是目录。 |
| `PermissionDenied` | 打开文件时权限不足。 |
| `IoError` | 其他打开错误、无法取得文件信息、非普通文件、读取或关闭失败。 |
| `TooLarge` | 文件超过上限，优先于编码错误。 |
| `InvalidUtf8` | 上限内的内容无法完整解码为 UTF-8。 |

**如何检查结果**

- 使用 `const data, err = readText(path, limit)`，也可给导入的函数起别名。仅支持双变量声明，不能将整对作为数组使用或直接导出。用 `_` 丢弃不需要的绑定。
- 闭包不能直接捕获双变量声明中的任一绑定。需要保留数据时，可在成功分支中先写 `const saved = data`，再捕获 `saved`。
- 配对错误用 `== null` 或 `!= null` 判断。可在成功分支或三元表达式的成功一侧读取数据，也可在失败分支用 `return`、`break`、`continue` 或 `throw err` 离开后再读。
- `jx check`、`run --check-safety` 和两种构建后端拒绝未证明成功的读取。仅打印错误、检查另一次调用或丢弃错误都无法证明成功。
- 普通 VM 实际读取未检查的结果时，成功则每个使用位置警告一次，失败则报运行时错误。JSON 诊断模式省略文本警告。进入函数或在 REPL 新一轮读取时要重新判断。
- 双变量返回不会自动触发 [`catch`](#异常处理)。需要传播时写 `if err != null { throw err }`。
- 取得错误类别后正常退出只运行 `defer`。若后续代码或清理报运行时错误，尚待执行的 `errdefer` 也会运行。详见[清理与首错](design.md#可恢复错误与清理)。

### 路径、新建文件、标准流与程序参数

Linux x86-64 的 VM、默认 ELF 和 Rust 后端共用[文件工具约定](file-tools.md)。以下可失败操作都沿用 `const value, err = …`。请先检查同一次调用的 `err == null`。

| 模块 | 入口与结果 |
| --- | --- |
| `std.path` | `joinPath(base, part)` 仅拼接字符串，拒绝绝对的第二项，保留 `..`。路径最多 4095 个 UTF-8 字节。 |
| `std.fs` | `writeTextNew(path, text)` 写完并关闭临时文件后发布，返回字节数。已有目标返回 `AlreadyExists`，保留原内容。 |
| `std.io` | `readStdin(limit)` 读到 EOF，超限多消费一个字节。`writeStdout(text)` 和 `writeStderr(text)` 原样写出，不加换行，返回字节数。 |
| `std.process` | `argCount()` 直接返回参数个数。`arg(i)` 从 0 取参数，越界返回 `ArgOutOfRange`，非法编码返回 `InvalidUtf8`。 |

文本读写每次最多 16 MiB。标准流由进程持有。程序写到标准错误的原始字节可能出现在引擎的 JSON 诊断行之前。

`setExitCode(code)` 从 `std.process` 导入，仅作语句。取值 0 到 255，默认 0。程序继续执行，正常退出采用最后设置的值。未处理的运行时错误以 1 退出。

[统计行数示例](../examples/file_lines.jx)演示如何获取路径、处理失败、排他新建报告并写到标准输出。为便于验证超限，示例的输入上限设为 26 字节。

[源码统计工具](file-tools.md#03-e1-源码统计工具)沿用这一上限，增加词法分析。成功后可在新报告和标准输出中查看行数、词法单元总数及分类计数。

### 用 JX 解析源码（开发版）

在仓库根目录运行 `jx run compiler/main.jx -- examples/scalar.jx` 可查看词法单元和节点数量。[前端手册](frontend.md)给出语法树遍历、首错诊断和 Unicode 分类示例。

### 目录、环境与子进程

Linux x86-64 的 VM、默认 ELF、Rust 后端与[两种自举后端](selfhost.md#linux-路径目录与进程)支持下列调用。

除 `processId()` 外都用 `const value, err = …` 接收结果。跨目标限制见[平台服务表](file-tools.md#05-c1-目录环境与子进程)。

| 模块 | 调用 | 成功值 |
| --- | --- | --- |
| `std.fs` | `makeDir(path)`、`removeDir(path)` | 原路径。只创建单层目录，删除仅限空目录。 |
| | `readDir(path, limit)` | 文件名之间以 NUL 分隔的字符串。空目录返回空串。上限按 UTF-8 字节计算。 |
| `std.os` | `currentDir()` | 当前工作目录的绝对路径。 |
| | `getEnv(name)` | 指定环境变量的值。缺失返回 `NotFound`，空值返回空串。 |
| | `processId()` | 直接返回当前进程的 `i32` 编号。 |
| | `runProcess(path, args)` | 等待子进程结束，返回 `i32` 退出码。子进程使用空环境，继承标准流和工作目录。 |

```jx
import { runProcess } from "std.os"
const code, err = runProcess("/bin/echo", ["甲 乙", "*"])
if err == null { print("exit", code) }
else { print("launch", err) }
```

示例逐项传递参数，输出 `甲 乙 *` 和 `exit 0`。可执行文件路径须包含斜杠。调用不会搜索 PATH 或解析 shell 表达式。非零退出码也是成功等待的结果。

[目录计数示例](../examples/directory_count.jx)读取 `JX_LIST_DIR`。变量缺失时使用当前工作目录。列举目录时先判断空串，再用 `split(names, fromCode(0))` 拆分。

### 在主循环里轮询子进程与标准输入

在 Linux x86-64 上运行 `jx run examples/poll_process.jx`。这个[示例](../examples/poll_process.jx)启动子进程，每轮读取两条输出并等待输入。输入 `q` 再回车或关闭标准输入可提前结束。

以下接口可用于普通 VM 和单线程协程。各 `jx build` 后端和自举编译器在导入处报 `函数名 requires the VM`，包括别名和未使用的导入。

其他平台的 VM 在配对调用中返回 `Unsupported`，调用 `pollStdinByte` 报运行时错误。

| 模块 | 调用 | 结果 |
| --- | --- | --- |
| `std.os` | `const child, err = spawnProcess(path, args)` | 启动后返回进程句柄。最多同时保留 64 个未关闭的句柄，超出返回 `TooLarge`。 |
| | `const code, err = tryWait(child)` | 运行中返回 `WouldBlock`。正常退出得到 0–255，被信号终止返回 `Signaled`。可重复查询。 |
| | `const text, err = readOutput(child, limit)` | 读取标准输出。目前无数据返回 `WouldBlock`，流已结束返回空串。 |
| | `const text, err = readErrorOutput(child, limit)` | 读取标准错误，规则相同。 |
| | `kill(child, force)` | 向进程组发送信号，`false` 发 SIGTERM，`true` 发 SIGKILL。已发送返回 `true`，主进程已结束返回 `false`。 |
| | `closeProcess(child)` | 强制终止整组，回收主进程，丢弃未读输出。首次返回 `true`，重复关闭返回 `false`。 |
| `std.io` | `pollStdinByte(timeoutMs)` | 返回一个字节 0–255，EOF 返回 -1，超时返回 -2。0 毫秒表示立即检查。 |

**启动与环境**。路径和参数限制同 `runProcess`。路径须含 `/`，最多 4095 字节。最多 128 项参数，连同每项末尾的 NUL 共计最多 65536 字节。路径和参数均不得含 NUL。

启动前刷新标准输出。直接执行指定程序，不搜索 PATH，也不解释 shell 语法。子进程继承当前目录和环境变量，**能读到环境中的密钥**。标准输入接 `/dev/null`。

**读取输出**。两条管道互相独立。每次最多读取 `limit` 个字节，范围为 4–65536，越界返回 `InvalidLimit`。跨块的 UTF-8 字符会留到下次读取。

遇到非法编码时先返回前面的合法文本，随后跳过错误序列并返回一次 `InvalidUtf8`。流末尾残缺的字符也会报错。下一次可继续读取。

每轮都要读取两条管道。任一管道写满都可能使子进程暂停，`tryWait` 不代读。主进程结束后，继续分别读取到空串或 `WouldBlock`。后代进程可能仍持有写端。

**资源回收**。成功启动后建议立即写 `defer closeProcess(child)`。只有关闭时才回收退出状态。别名共享同一句柄，关闭后再读、查询或发信号会报 `process closed`。

最后一个引用释放、普通运行正常或报错退出、退出 REPL 时会清理剩余句柄。后代进程如果自行离开进程组（例如调用 `setsid`），组信号将无法终止它。

**实时按键**。`pollStdinByte` 接受 0–60000 毫秒，越界或读取失败报运行时错误。支持管道、流套接字、终端和 `/dev/null`，拒绝普通文件。它保持终端模式，通常要等回车才能读到输入。

协程任务里的 `pollStdinByte` 与 `awaitStdinByte` 共用输入队列，等待时其他任务可以继续运行。即使传 0 也会让出一次。协程清理回调不能调用 `pollStdinByte`。

要即时响应中文、方向键或 Ctrl+C，请用 `std.tui.openScreen(false)` 开启原始模式，再用 `readEvent(ms)`。此时两种字节读取都会报错。程序应自行处理 `ctrlC` 事件。

`readEvent(ms)` 是同步调用。协程中可用 `readEvent(0)` 立即检查按键，空闲时调用 `sleepMs(10)` 让其他任务继续执行。

`closeScreen()`、正常退出或报错退出时会恢复终端。若 JX 被信号直接终止，终端和子进程都可能来不及清理。普通终端模式下按 Ctrl+C 也有此风险。

### 网络与回环测试（开发版）

```sh
jx run examples/network.jx --coroutines server client compute
# computing
# 42
# done
```

[示例](../examples/network.jx)绑定本机回环地址，由系统选择端口。客户端发送两个字节并关闭写端。服务端逐字节读取并求和。计算任务等待服务端完成清理。

在 [网络接口手册](network.md) 查看同步调用、协程调度、超时、短写、半关闭、UDP 空包及 HTTP 和 WebSocket 的使用限制。

### 时间与随机数

[示例](../examples/time_random.jx)在 Linux x86-64 的 VM、JX ELF 和 Rust 参考后端运行。用 `jx run examples/time_random.jx` 查看。

| 模块 | 调用 | 结果 |
| --- | --- | --- |
| `std.time` | `unixMillis()` | `i64`，从 1970-01-01 UTC 零时起算的毫秒数。系统校时可能使它回退 |
| | `formatUtc(millis)` | 按公历生成 UTC 字符串，保留三位毫秒。年份超出 0001–9999 返回空串 |
| | `monotonicNanos()` | `i64`，单调时钟的纳秒读数。起点未指定，用两次读数相减测量耗时 |
| `std.random` | `RandomV1(seed)` | 以一个 `i32` 种子创建独立的模拟随机流，支持零和负数种子 |
| | `stream.nextI32()` | 推进一次并返回带符号的 32 位整数 |
| | `stream.nextF64()` | 推进一次，取高 31 位除以 2³¹，结果在 `[0, 1)` |
| | `secureI32()` | 从 Linux 系统随机源读取 4 个字节，按小端解释为 `i32` |

```jx
import {formatUtc} from "std.time"
import {RandomV1} from "std.random"
print(formatUtc(-1)) // 1969-12-31T23:59:59.999Z
const stream = RandomV1(42)
print(stream.nextI32(), stream.nextI32()) // -638953894 504890879
```

V1 固定使用 xorshift128，初始四个字依次为 123456789、362436069、521288629 和种子的位模式。每轮输出更新后的第四个字。版本、种子和调用顺序相同时可重放。仅用于模拟，不能用于安全用途。

时钟和系统随机源都在运行时读取。时钟不可用或读数溢出时报告错误。`secureI32()` 使用 `getrandom`，被中断后重试，短读时继续读取，失败时报错，绝不改用模拟流。

### `std.compare` 深比较

`deepEqual(a, b)` 从左到右各求值一次，返回 `bool`。它不调用 `equals` 或 `compareTo`，也不改变 `==`、`!=`、`switch` 和排序的行为。设计理由见 [`equals` 保持普通方法](language-choices.md#equals-保持普通方法)。

```jx
import { deepEqual } from "std.compare"

struct Point { x: i32 }
const p = Point{x: 7}
const a = [p, p]
const b: Point[] = [Point{x: 7}, Point{x: 7}]

print(p == b[0], deepEqual(a, b)) // false true
p.x++
print(deepEqual(a, b), a[1].x, b[1].x) // false 8 7
```

- 数组先比长度，再从下标 0 起逐项比较。定长和动态数组可以相等，两边都是空数组时元素类型可以不同。
- 结构体和类按实际声明的类型区分。即使通过父类参数传入，父类和子类的实例也不相等。同一类型按布局顺序比较全部字段，包括打印时隐藏的组合组件。
- VM 和独立 ELF 中的动态对象要求键集合相同，按左侧字段顺序在右侧查找同名键。键的插入顺序可以不同。
- 其余值沿用严格相等规则。文本按内容比较，资源句柄要求类型和身份都相同。`i32` 和 `f64` 可以按数值相等，正负零相等。`NaN` 与自身不相等，因此含有 `NaN` 的数组与自身深比较也会返回 `false`。

遍历按深度优先进行，遇到首个差异就返回 `false`。每次调用独立记录已展开的左右容器对。只有同一对容器再次出现时才跳过子项，所以共享子对象和内容相同的多个副本可以相等。

每次调用最多检查 65,536 对值，根和命中记录的子项各计一次。下一对会在调用处报告 `deep comparison limit exceeded` 并执行正常的错误清理。长度为 65,535 的两个整数数组可完整比较，长度为 65,536 时若首项不同仍能立即返回 `false`。

可运行[示例](../examples/deep-equal.jx)核对结果。严格 AOT 仍遵循各后端已有的类型限制。VM 和独立 ELF 可深比较动态对象及浮点数组。

### `std.resource`：受管缓冲区与租约

```typescript
import { buffer, borrowRead, borrowWrite, read, write, release, close, tryClose, state } from "std.resource"
const b = buffer(1)
{
    const w = borrowWrite(b)
    defer release(w)
    write(w, 0, 42)
}
{
    const a = borrowRead(b)
    defer release(a)
    print(tryClose(b), state(b)) // false open
    const c = borrowRead(b)
    defer release(c)
    print(close(b), state(b)) // false closing
    print(read(c, 0), release(a), release(a)) // 42 true false
}
print(state(b), close(b)) // closed true
```

| 调用 | 约定 |
| --- | --- |
| `buffer(n)` | 创建固定长度、全零的 `i32` 缓冲区。`n` 必须是 `i32`，允许 0 到 1,048,576 个元素，含两端。限制按单次分配计算。 |
| `borrowRead(b)`、`borrowWrite(b)` | 分别取得共享读租约、独占读写租约。检查覆盖整个缓冲区，不按下标分区；租约冲突或句柄不在 `open` 状态时立即报错，不排队等待。 |
| `read(l, i)`、`write(l, i, v)` | 只通过有效租约访问，`i` 和 `v` 都必须是 `i32`，`0 <= i < n`。写入还要求写租约，并返回写入的值。参数按源码顺序求值后再检查租约是否有效。 |
| `release(l)` | 首次归还返回 `true`，重复归还返回 `false`。此后所有别名读写都报错；重新申请也不会让旧租约恢复有效。 |
| `tryClose(b)` | 已转出或有活动租约时返回 `false`，状态不变。否则立即关闭并返回 `true`。 |
| `close(b)` | 已转出时只返回 `false`。否则停止接收新租约，已有租约可继续按原权限访问，最后一份归还才释放存储。返回值表示此刻是否已经关闭，不表示请求是否已收到。 |
| `transfer(b)` | 仅限开放且无活动租约的缓冲区。返回新句柄，把原存储和清理责任交给它；不满足条件则报错，不改变原状态。 |
| `tryTransfer(b)` | 成功时与 `transfer` 一样。遇忙、关闭中、已关闭或已转出时原样返回输入句柄；不会等待、强制归还租约或重新开放资源。参数类型错误仍报错。 |
| `state(b)` | 返回字符串 `open`、`closing`、`closed` 或 `transferred`。已关闭时两种关闭操作都返回 `true`；已转出时都返回 `false`，不会影响接收方。 |

缓冲区和租约是两种不同的不透明值，类型由调用推断，不添加同名类型关键字。打印只显示 `<buffer>` 或 `<lease>`，相等比较看身份。可通过函数、模块、数组和清理记录保存同一份租约；复制只增加别名，不会产生新的借用。需要独立归还的读者应分别调用 `borrowRead`。这与不能逃逸的 `&` 局部借用不同。运行时的权限、关闭和边界检查不依赖 `--check-safety`。

建议取得租约后立即登记 `defer release(l)`，需要负责关闭的一方登记 `defer close(b)`。两者可按任一顺序执行，但只有归还完毕才会看到 `closed`。`errdefer` 只覆盖失败路径。没有显式归还时，最后一个租约别名消失会自动归还，不按源码中的最后一次读取提前归还。块内局部值与清理记录按声明或登记的逆序退出；先声明租约、后登记观察函数，函数仍能观察到占用。顶层变量可由模块或 REPL 继续持有，不能把一次输入结束当成所有变量销毁。失败输入的名称回滚不会撤销已执行的关闭。

普通实参会保留到调用，临时租约被 `read` 消耗且没有其他别名时可在下一个实参求值前归还。没有待执行清理的 JX 函数尾调用在求完实参后释放调用方局部值，传给被调用方的值仍有效。有清理的返回路径先计算结果，结果中的租约保留到本帧清理结束；清理失败时不把结果交给调用方。

#### 转移与重试

```typescript
import { buffer, borrowWrite, borrowRead, write, read, release, transfer, tryTransfer, close, state } from "std.resource"
fn send(source) {
    defer close(source)
    const writer = borrowWrite(source)
    write(writer, 0, 42)
    const attempt = tryTransfer(source)
    print(attempt == source, state(source)) // true open
    release(writer)
    return transfer(source)
}
const old = buffer(1)
const copies = [old]
const next = send(old)
defer close(next)
print(state(copies[0]), close(old), state(next)) // transferred false open
print(read(borrowRead(next), 0)) // 42
```

- **判断结果**：保存输入再比较句柄身份。`const next = tryTransfer(old)` 后，`next != old` 才算成功。失败时返回的是原句柄，不是空值，也不是新的所有者。`open` 仍可能有活动租约，不能只靠状态判断能否转移。需要重试时应先归还全部租约；同一块内尚未执行的 `defer release(l)` 不算已归还。
- **谁能操作**：同一份存储同时只有一代有效句柄，同代仍允许别名。交接不复制元素。新旧句柄不相等；旧句柄的变量、数组元素、模块导入和已捕获实参都永久处于 `transferred`。不能再通过它们申请读写租约或执行 `transfer`，即使新句柄后来关闭也不例外。重复交接不会让更早的别名重新有效。这是运行时检查，不是编译期禁止复制变量。
- **谁负责关闭**：发送方可以预先登记 `defer close(source)`。交接被拒绝时它仍负责原句柄；成功后该调用只返回 `false`，接收方应对新句柄重新登记清理。`defer close(transfer(b))` 登记时就交接，退出时关闭新句柄。不要用 `defer transfer(b)` 发送资源：它会在退出时才尝试交接，返回值会被丢弃。
- **提交时机**：交接调用成功就是提交点，不等待外层调用、赋值或整行 REPL 输入成功。之后的错误和名称回滚不会恢复旧句柄。没有保留新句柄及其租约时，存储随最后一份持有关系销毁。

`std.resource` 仅支持内存缓冲区，不包含原生地址、直接跨线程传递租约、文件操作及通用 `move` 语法。`std.task` 提供独占存储交接、只读扫描和区间写回。见[关闭示例](../examples/resources.jx)、[所有权转移示例](../examples/ownership.jx)、[双读者基准](../examples/bench/resources.jx)和[接力基准](../examples/bench/ownership.jx)。

### `std.task`：单槽投递与接收前取消

一个槽位最多保管一份尚未接收的缓冲区。提交、接收和取消都是同步操作，不等待槽位腾空或新数据到达。它们不创建任务、线程或协程。

```typescript
import { buffer, state, close } from "std.resource"
import { slot, submit, status, cancel, receive, shutdown } from "std.task"
const q = slot()
defer shutdown(q)
const a = buffer(1)
const b = buffer(1)
defer close(a)
defer close(b)
const first = submit(q, a)
const refused = submit(q, b)
print(status(first), state(a), status(refused), state(b)) // queued transferred full open
print(cancel(first), status(first)) // true cancelled
const retry = submit(q, b)
const owner = receive(q)
defer close(owner)
print(status(retry), cancel(first), cancel(retry)) // received false false
```

| 调用 | 约定 |
| --- | --- |
| `slot()` | 创建一个空槽。槽位可有多个别名，所有别名操作同一个槽。 |
| `submit(q, b)` | 每次提交都返回独立票据。接受时原句柄立即转出，数据留在槽内；拒绝时不改变资源、已有投递或清理责任。参数类型或数量不对仍报错。 |
| `status(t)` | 返回该次提交的状态字符串。只有 `queued` 还可能变化，其他结果都是终态。 |
| `pending(q)` | 此刻是否有待接收的数据，不预留接收权。空槽与已断开的槽都返回 `false`。 |
| `receive(q)` | 取出唯一一份待接收的数据，返回新的缓冲区句柄，票据变为 `received`。空槽报 `task slot is empty`，断开时报 `task slot is disconnected`。 |
| `cancel(t)` | 只有该次投递仍在等待接收时才回收其存储、腾空槽位，票据变为 `cancelled`，返回 `true`。其他情况均返回 `false`，不会影响后来提交的资源。 |
| `shutdown(q)` | 首次永久断开返回 `true`，重复断开返回 `false`。尚未接收的数据被回收，票据变为 `discarded`。不影响已经接收的资源。 |

**如何处理拒绝**：先看槽位，已断开返回 `disconnected`，已占用返回 `full`。槽位可用时才看来源：`closing`、`closed`、`transferred` 表示句柄不可用，`borrowed` 表示仍有租约。以上均为拒绝票据，可在解除占用、归还租约或更换槽位后用仍有效的来源重试。判断是否接受要用票据，不要把 `state(b) == "transferred"` 当作证明：传入的可能已经是旧句柄。

**谁回收**：成功提交就是交接点。发送方保留的旧别名、原有 `defer close(b)` 都不能再操作数据。取消不会把所有权退回发送方。接收后由接收方负责关闭；接收前可用 `errdefer cancel(t)` 在失败路径取消。丢弃票据不等于取消，它也不会令槽位保活。最后一个槽位别名销毁时，尚未接收的数据自动回收，效果与 `shutdown` 对待收数据的处理相同。因此 `status(submit(slot(), buffer(1)))` 是 `discarded`，需要接收时请保留槽位。

`submit` 只在两个实参都成功求值后检查准入；之后的错误或 REPL 名称回滚不会撤销已完成的提交。若槽位仍可访问，投递仍可接收，除非清理已经将它取消或断开。槽位和票据均为不透明身份值，打印为 `<task slot>` 和 `<ticket>`。见[示例](../examples/handoff.jx)与[投递基准](../examples/bench/handoff.jx)。

### `parallel`、`parallel all` 与 `std.task` 后台扫描

要让原生线程处理一份投递，在 `parallel` 或 `parallel all` 内调用 `startScan(q)`。它计算**包含当前位置**的 `i32` 前缀和，例如 `[5, -2, 7]` 变为 `[5, 3, 10]`。允许空缓冲区，每次加法都检查溢出。块内的普通 JX 语句仍按顺序执行；只有显式启动的扫描或标量变换在其他线程工作。

```typescript
import { buffer, borrowWrite, borrowRead, write, read, close } from "std.resource"
import { slot, submit, status, startScan, join, joined, resultBuffer } from "std.task"

fn launch() {
    const q = slot()
    const b = buffer(3)
    write(borrowWrite(b), 0, 5)
    write(borrowWrite(b), 1, -2)
    write(borrowWrite(b), 2, 7)
    const t = submit(q, b)
    parallel all {
        const w = startScan(q)
        print(status(t), joined(w)) // started false
        return w
    }
}
const w = launch()
print(joined(w), join(w)) // true completed
const sums = resultBuffer(w)
defer close(sums)
print(read(borrowRead(sums), 2)) // 10
```

| 调用 | 约定 |
| --- | --- |
| `startScan(q)` | 从槽中独占取出已提交的数据，返回不透明句柄 `<work>`。投递票据终态为 `started`，槽可立即复用。此后 `cancel(t)`、`shutdown(q)` 和销毁槽位都不影响扫描。 |
| `startMap(q, f)` | 与 `startScan` 使用相同的交接、等待和结果规则，但对每一项独立执行指定的 JX 标量函数。 |
| `requestStop(w)` | 仅首次在结果提交前赢得竞争的请求返回 `true`。线程每处理至多 256 项检查一次，并在提交前再次仲裁。接受请求不表示已经退出，不能据此回收数据。 |
| `joined(w)` | 是否已经等待任务退出并保存终态。即使实际计算已结束，尚未等待也返回 `false`。不是进度查询。 |
| `join(w)` | 阻塞至任务退出，返回 `completed`、`cancelled` 或 `expired`。失败时报错，例如 `worker i32 overflow`。所有别名重复等待得到相同终态，不重复回收。 |
| `resultBuffer(w)` | 先等任务退出，再从成功结果取得新缓冲区。`planWriteMap` 写回原缓冲区，不提供独立结果。再次提取报 `worker result already taken`；单任务主动停止报 `worker was cancelled`；组取消、到期或同组失败导致的中断报告原始原因。取消或失败都不会交出半成品。 |

**启动与拒绝**：调用时须处于任务组中，包括由组内调用的函数或导入助手。按最内层组归属，同一 JX 执行线程的所有嵌套组合计最多 16 个尚未等待的任务。即使任务已经算完，仍需 `join`、确认完成的 `joinFor` 或 `resultBuffer` 才腾出名额。先检查组、已记录的快速失败或停止原因和名额，再检查断开和空槽；任何拒绝或创建线程失败均不取走原投递，不撤销先前的 `submit`。失败后能否接收仍取决于槽位是否保留。

**退出顺序**：组在进入块时登记，块内后来登记的清理先按逆序执行，随后组等待，再执行外层清理。普通结束、`return`、`break` 和 `continue` 都会等全部子任务；`parallel all` 将未显式等待的失败按组内启动序号汇总，不会因其中一个子任务失败取消其他子任务；`parallel` 的失败处理见下节。组退出时才发现的失败能触发外层 `errdefer`，不会重放内层已跳过的清理。父代码、显式等待或清理报错时，在下一条清理执行前，所有正在退出的任务组先停止接收工作并向未结束的子任务请求停止。已提交的结果不撤销。清理仍按原顺序执行，随后逐组等待线程退出，保留首错。单任务 `requestStop` 成功本身不是父作用域错误。

**在错误清理中等待**：例如 `after(a, b)` 之后又执行 `after(b, a)` 导致死锁错误，此时 `errdefer` 里的 `join(a)` 会等到 `cancelled`，不会隐式放行原计划。正常返回时登记的 `defer` 仍可等待并放行计划。不要直接在报错的组内补提工作：`startScan` 等启动调用会被拒绝，原投递仍在槽内。确需由清理函数启动工作时，可以在该函数内另建 `parallel` 块；新组不继承父错误导致的禁止准入，但仍继承父组的绝对期限和已生效的整组停止。

丢弃句柄不会脱离任务组。可以把句柄存入数组或返回给调用者，但线程不会越过所属组的退出点。未取走的成功结果随最后一个持有者销毁而释放。REPL 失败输入同样执行组清理，已经启动的投递不回滚。`parallel` 不调度通用 JX 回调、脱离任务或用户自定义协程。单线程 VM 协程另由 `--coroutines` 启用。见[双任务示例](../examples/workers.jx)与[四路前缀和基准](../examples/bench/workers.jx)。

### 任务依赖与死锁检测

需要指定计算顺序时，先把任务放进同一批计划，再声明依赖。**依赖只规定顺序，不转交前驱的数据，也不代表它成功了。** 不需要依赖的任务仍可用 `startScan` 或 `startMap` 立即运行。

```typescript
import { buffer } from "std.resource"
import { slot, submit, planScan, after, afterEither, runPlan, join } from "std.task"

fn prepare(q) {
    submit(q, buffer(1))
    return planScan(q)
}
const q = slot()
parallel {
    const a = prepare(q)
    const b = prepare(q)
    const c = prepare(q)
    afterEither(a, b, c)
    after(b, a)
    // C 能独立完成，所以顺序是 C、A、B。此处再加 after(c, b) 会报死锁。
    runPlan()
    print(join(b), join(a), join(c)) // completed completed completed
}
```

| 调用 | 约定 |
| --- | --- |
| `planScan(q)`、`planMap(q, f)` | 立即移交存储、将票据置为 `started` 并占用一个未等待名额。放行前不计算。`planMap` 与 `startMap` 使用相同的函数检查。 |
| `planReadScan(b)`（v0.1.7） | 从缓冲区 `b` 取得独立读权限，计算前缀和。输入不转移，不需要投递槽。返回的任务句柄与其他计划任务一样参与依赖和等待。 |
| `planRangeScan(b, lo, hi)`（v0.1.7） | 只读借用 `[lo, hi)`。从零开始累加，独立结果长度为 `hi - lo`。 |
| `planWriteMap(b, lo, hi, f)`（v0.1.7） | 独占缓冲区的 `[lo, hi)`，将封闭标量函数 `f` 应用于各元素。最后一个区间任务确认结束后，将成功区间写回原缓冲区。 |
| `after(w, a)` | `w` 在 `a` 提交终态后计算。 |
| `afterBoth(w, a, b)` | 两个前驱都提交后计算。 |
| `afterEither(w, a, b)` | 任一前驱提交即可计算；不会取消另一个前驱。 |
| `runPlan()` | 封闭并放行最内层组当前批次，返回 `true`；没有待放行任务时返回 `false`。不等待结果。此后新建任务属于下一批。 |

**计划任务的调度（v0.1.7）**：每组按需创建两条基础线程。至少三个各含 65,536 项以上的任务就绪时，按需求和系统可用并行度扩至最多八条。等待依赖的任务不占用执行线程。扩容失败仍由已有线程完成任务。组内不同批次复用线程，离组才回收。

自研 ELF 用 Linux `clone` 创建线程，用 `sched_getaffinity` 查询可用 CPU。查询或额外线程创建失败时仍用已有线程。当前使用标量计算，不使用参考运行时的 AVX2 或空闲分片缓存。

任务每处理 4,096 项让出一次执行机会，队列为空时可直接继续。恢复时沿用原缓冲区和累加值，至多每 256 项检查一次停止请求。

对独立线程，`join` 必须等到线程退出。对计划任务，`join` 等待任务本身退出，不等待共享线程退出；`joinFor` 无需额外的等待线程。组退出时才回收共享线程。`startScan`、`startMap` 仍使用独立线程，普通同步代码不会因此自动切换。

每个任务最多登记一条规则，成功返回 `true`。所有实参都必须属于当前最内层组同一个待放行批次。别名指向同一任务，两个前驱相同相当于只等一个。已放行、已停止或立即执行的任务不能登记新依赖。登记时就检查能否排出完成顺序，不依赖 `--check-safety`。没有可完成路径时报 `task dependency deadlock`，指出从本次登记出发的任务链和文件行列。截止时间可以终止整组，但不能使不可能的执行顺序合法。普通 `timeout` 不是死锁证据。

- `join`、`joinFor`（包括零毫秒轮询）或 `resultBuffer` 等待仍待放行的任务时，自动放行它所在的整个批次。等待已停止的任务或旧批次不会启动新批次。正常离组时剩余计划在块内清理之后自动放行；错误退出则请求停止并等待退出。
- 前驱失败或取消也会提交终态。`parallel all` 中下游可继续，`parallel` 中失败触发同组快速停止。`requestStop` 只是请求，不能立刻解除其他任务的等待。取消组或组到期也会让未放行的任务退出。
- 依赖解除不等于 `join`：此时 `joined` 仍可能是 `false`，不能据此释放名额。只有父线程确认退出后才能提取结果。计划不允许工作函数自行调用 `join`，也不检测外部程序、系统锁或网络通信中的死锁。

完整示例见[四任务依赖](../examples/waits.jx)和[四路依赖基准](../examples/bench/waits.jx)。

### 只读扫描：借用输入而不转交（v0.1.7）

使用 `planReadScan(b)` 时，父任务保留 `b`。多个计划任务和本地读租约可以共享原始数据。每份成功结果占用另一个同长度的缓冲区。如果不再需要原始数据，用 `submit` 和 `planScan` 可以原地扫描。

```typescript
import { buffer, borrowWrite, write, borrowRead, read } from "std.resource"
import { planReadScan, resultBuffer } from "std.task"
const b = buffer(2)
write(borrowWrite(b), 0, 5)
write(borrowWrite(b), 1, 3)
parallel all {
    const work = planReadScan(b)
    const sums = resultBuffer(work)
    print(read(borrowRead(b), 1), read(borrowRead(sums), 1)) // 3 8
}
```

- 从计划成功开始保留读权限，包括等待依赖期间。活跃写租约会使计划失败。反过来，借用期间即使通过别名也不能写入、转移或成功投递输入。
- `join`、确认终态的 `joinFor`、`resultBuffer` 或离组等待归还对应任务的权限。依赖解除、`requestStop` 成功、`joinFor` 返回 `timeout` 都不归还。一个任务退出不影响其他读者。
- `close` 停止新的借用，现有任务可以读到结束；最后一个读者退出后完成关闭。失败、取消和到期不发布部分结果。检查始终开启。见[双任务示例](../examples/read_scan.jx)。

### 区间读写共存（v0.1.7）

`planRangeScan(b, lo, hi)` 和 `planWriteMap` 使用相同的半开边界。读区间可以相交，也可以完全相同；与写区间相交就拒绝，不会排队等候。空区间不与其他区间相交，但仍占用任务名额并阻止转移。

例如 `b` 的值为 `1, 2, 3, 4, 5, 6` 时，以下任务可以同时执行：

| 任务 | 结果 |
|---|---|
| `planWriteMap(b, 0, 3, double)` | 将前三项改为 `2, 4, 6` |
| `planRangeScan(b, 3, 6)` | `resultBuffer` 返回 `4, 9, 15` |
| `planRangeScan(b, 4, 6)` | `resultBuffer` 返回 `5, 11`，不含下标 3 的值 |

此时 `planRangeScan(b, 2, 6)` 会因下标 2 的写权限被占用而失败。`borrowRead`、`planReadScan` 读取整个缓冲区，只能与只读区间共存。`borrowWrite` 需要整个缓冲区空闲。

确认单个读任务结束即可归还其区间。已经成功的写区间要等同一缓冲区最后一个区间任务确认结束，才能再次借用。等待超时不归还权限。见[混合读写示例](../examples/mixed_ranges.jx)。

### 分片写回：并行变换同一个缓冲区（v0.1.7）

`planWriteMap(b, lo, hi, f)` 仅用于 `parallel` 或 `parallel all`。`f` 的要求与 `planMap` 相同。要独占整个缓冲区，传入 `0` 和创建时的长度。要并行处理，按半开区间分片：

```typescript
import { buffer, borrowRead, read } from "std.resource"
import { planWriteMap } from "std.task"
fn inc(x: i32): i32 => x + 1
fn dec(x: i32): i32 => x - 1
const b = buffer(8)
parallel all {
    planWriteMap(b, 0, 4, inc)
    planWriteMap(b, 4, 8, dec)
}
const r = borrowRead(b)
print(read(r, 3), read(r, 4)) // 1 -1
```

- **准入**：要求 `0 <= lo <= hi <= 长度`。相邻区间可并行，空区间不调用 `f`。同一存储上重叠写入会立即报错，别名、嵌套组和 `after` 都不能绕过检查。
- **权限**：存在写任务或待写回结果时，不能整区读写、整区扫描、转交或成功投递。`close` 停止新的借用，等待现有权限归还后完成关闭。
- **写回**：每个任务直接读取原输入，另为区间暂存等长输出。最后一次 `join`、确认终态的 `joinFor` 或离组等待负责写回。此前成功区间仍被占用；想再次加工同一区间，先等待该缓冲区的全部区间任务。
- **失败**：失败、取消或到期的区间保留原值；已经成功的区间仍写回。这不是整组回滚。`requestStop` 和超时不提前归还权限。
- **结果**：用 `join` 等待，不用 `resultBuffer`。后者会先等待，成功写任务随后报错，不会撤销写回。需要独立结果时用其他计划接口。

完整示例见[左右分片](../examples/write_map.jx)。

**重复处理同样大小的数据**：完成 `planReadScan` 或 `planRangeScan` 的结果读取后，可用 `close` 或 `defer close` 关闭结果。所有权限归还后，该空间可在同一外层任务组中复用。仍在读取或已转交的存储不会被拿走。

`planWriteMap` 无需手动归还暂存空间。VM 和 Rust AOT 的空闲缓存最多 4 MiB，最外层任务组结束时释放。等长输出可以复用，旧内容不作为输入，全部计算成功后才可见。`buffer(n)` 仍返回全零缓冲区。缓存不改变 `join`、失败、取消、关闭或别名规则。

**CPU 向量加速（v0.1.7）**：VM 与严格 AOT 在 x86-64 上运行时检测 AVX2。前缀和与部分封闭映射一次处理八个 `i32`，不需要用户设编译参数。未检测到支持、数据过短或不足八个元素的尾部，均按标量计算。

除 `x + 3`、`x - 2`、`-2 * x`、`x & 255`、`x | 1`、`x ^ 7` 外，还可加速以下直接返回的表达式：

| 形式 | 示例 | 检查 |
|---|---|---|
| 平方 | `x * x` | `46341` 和 `-46341` 均溢出 |
| 常量乘加 | `x * 7 + 13` | 先检查乘积，再检查加法 |
| 绝对值 | `x < 0 ? -x : x` | 最小 `i32` 取负仍报错 |
| 限幅 | `x < -10 ? -10 : (x > 11 ? 11 : x)` | 边界次序交叉时保留原分支顺序 |

前缀和中途溢出仍报错，即使后续项会把总和带回合法范围。未识别的表达式按原顺序执行，不要求修改源码。

### `startMap`：隔离的标量变换与快速失败

```typescript
import { buffer, borrowWrite, write, borrowRead, read, close } from "std.resource"
import { slot, submit, startMap, resultBuffer } from "std.task"

fn magnitude(x: i32): i32 => x < 0 ? -x : x
const q = slot()
const b = buffer(2)
write(borrowWrite(b), 0, -7)
submit(q, b)
parallel {
    const job = startMap(q, magnitude)
    const result = resultBuffer(job)
    defer close(result)
    print(read(borrowRead(result), 0)) // 7
}
```

第二个实参是**顶层函数名**，不是 `magnitude()` 的调用结果，也不是字符串。可使用导入别名或后声明的函数。入口及其助手都只接受一个显式标注的 `i32` 参数和显式 `i32` 返回类型。支持箭头表达式或全部路径都返回的函数块。空缓冲区不执行函数体。

**局部常量与纯函数组合**：可用 `const` 保存 `i32` 或 `bool` 中间值，类型可推断，也可显式标注。支持嵌套块、`if` / `else` 和提前 `return`。助手使用单个位置实参直接调用，不能把函数存入变量。下面的标定函数先过滤缺测值，避免对不需要的输入执行校正：

```typescript
import { buffer, borrowWrite, write, borrowRead, read, close } from "std.resource"
import { slot, submit, startMap, resultBuffer } from "std.task"

fn calibrate(x: i32): i32 {
    const missing: bool = x < 0
    if missing { return 0 }
    const corrected = adjust(x)
    if corrected > 100 { return 100 }
    return corrected
}
fn adjust(x: i32): i32 => x * 2 + 3
const q = slot()
const b = buffer(1)
write(borrowWrite(b), 0, 7)
submit(q, b)
parallel {
    const result = resultBuffer(startMap(q, calibrate))
    defer close(result)
    print(read(borrowRead(result), 0), calibrate(7)) // 17 17
}
```

- 支持整数和布尔常量、一元负号、`+ - * % & | ^`、整数比较和三元选择。条件必须为布尔值。运行时只计算选中分支；被执行的初始化式、实参和操作数按顺序各算一次，即使结果没有被使用，溢出和取模零也会报错。助手返回只结束本次调用。
- 块内声明从块首遮蔽外层同名变量或函数。初始化完成前不能读它或把同名外层函数当作调用目标。导入的变换使用声明模块中的助手，包括没有导出的私有助手。
- 每项变换最多 **64 个展开节点**，入口算第一层，最多 **8 层调用**。每个表达式节点、`const` 声明、`if` 和独立嵌套块各算一个，`return` 只计算返回表达式。两个分支都计入；每处调用除实参和调用节点外，还要计入被调用函数的全部成本。此上限不限制普通 JX 调用或缓冲区元素数。
- 不支持 `let`、赋值、解构、循环、不可达的后续语句、默认参数、捕获全局变量、容器、资源、递归、方法、间接调用或内置函数（包括 `join` 和再次启动任务）。即使不启用 `--check-safety`，不合格的变换也在模块运行前被拒绝。见[完整标定示例](../examples/kernels.jx)及[双路基准](../examples/bench/kernels.jx)。

REPL 中助手应在同次输入或更早的输入中定义。普通输入运行到报错时已保留的函数仍能用作变换；含导入的输入失败时，新函数与其变换摘要一起回滚。

**如何选择任务组**：

- `parallel { ... }`：以第一个提交失败的子任务为准，不以启动顺序为准。失败线程立即请求停止本组仍在运行的兄弟任务，未开始等待也生效。已完成的结果不撤销。记录失败后再启动会报告原始原因，不取走待收投递。与失败并发、已获准的启动可能返回一个随后被取消的任务。`join` 对因兄弟失败而中断的任务返回 `cancelled`，`resultBuffer` 则报告根因。主动 `requestStop` 不会引发连锁取消。
- `parallel all { ... }`：继续运行其他任务，离组时按启动顺序汇总子任务错误。适用于希望各路独立完成的工作。

两种模式都不会强制中断父线程的普通语句。父路径自身已报错时保留父错误，包括显式等待时报出的错误。嵌套组独立处理失败；内层错误传回父路径后才使外层沿错误路径退出。当前不提供脱离任务或任意 JX 闭包。见[双路变换](../examples/parallel.jx)和[四路基准](../examples/bench/parallel.jx)。

### 限时等待、任务组截止时间与取消传播

```typescript
import { buffer, close } from "std.resource"
import { slot, submit, startScan, setDeadline, joinFor, join, resultBuffer } from "std.task"

const q = slot()
submit(q, buffer(8192))
parallel all {
    print(setDeadline(30000)) // true
    parallel {
        print(setDeadline(60000)) // false，不能延长继承的期限
        const w = startScan(q)
        if joinFor(w, 0) == "timeout" {
            join(w)
        }
        print(joinFor(w, 0), close(resultBuffer(w))) // completed true
    }
}
```

时长均为非负 `i32` 毫秒，使用单调时钟。**`timeout` 表示本次观察没有等到结果，`expired` 表示任务已因组期限而停止并确认退出。**

| 调用 | 约定 |
| --- | --- |
| `joinFor(w, ms)` | 在这次等待的预算内确认退出就与 `join(w)` 相同，包括报告任务错误；否则返回 `timeout`。不会发出停止请求、消费结果、改变 `joined` 或腾出组名额。可以对任一别名重试。 |
| `setDeadline(ms)` | 从调用时刻起，尝试为最内层组设置更早的截止时间。首次设置或确实缩短返回 `true`，相同或更晚、组已停止或已快速失败返回 `false`。`0` 表示立即到期。 |
| `cancelGroup()` | 首次成功请求停止整个当前组返回 `true`；重复请求、已有更早到期或快速失败返回 `false`。与 `requestStop(w)` 不同，整组取消使该组退出时报错。 |

**何时可重试**：`joinFor(w, 0)` 只轮询已确认的结果，不等待计算或线程本地析构。计算结束并不等于线程已经退出。首次轮询即使遇到已算完的线程，也可能只启动退出确认并返回 `timeout`。自研 ELF 直接通过 `futex` 等待内核清除线程 ID，不创建等待辅助线程。VM 和 Rust AOT 对 `startScan`、`startMap` 的所有别名共用至多一个按需创建的等待辅助线程；创建失败时报 `cannot start timed wait observer`，普通等待和离组回收责任仍在。观察截止后才确认的结果留给下次等待。线程创建、调度和清理有开销，时长不是硬实时返回保证。

**何时停止**：两种组都支持期限和取消，组外调用 `setDeadline` 或 `cancelGroup` 报错。内层继承外层的绝对截止时间和已生效的整组取消，内层缩短期限不会修改外层。父线程上的普通语句不会被抢占。组在准入、每批至多 256 项的检查点、提交及退出时检查期限。到期和组取消都拒绝新的启动且不取走待收数据；仍在运行的工作协作停止，已提交的结果不被撤销。

**何时清理**：等待超时不会触发清理。组期限涵盖整个块，包括父代码、块内清理及等待时间。即使没有子任务，到期或整组取消仍会在退出时报 `task group deadline exceeded` 或 `task group cancelled`，并触发外层 `errdefer`。`join` 对因组取消停止的工作返回 `cancelled`，因组到期停止的工作返回 `expired`。`parallel all` 保留此前已提交的任务失败并附上组停止原因；父路径本来就有错误时仍保留首错。离开任务组一定会等全部线程退出，可能超过设定期限。

见[限时等待示例](../examples/deadline.jx)和[双路基准](../examples/bench/deadline.jx)。

### 串联两个后台任务

依赖只规定前后顺序。要让第二个任务处理第一个任务的结果，由父线程调用 `resultBuffer` 取得新句柄，再用 `submit` 转交。每一次转交都要求没有活动租约。下面把 `[7, -3, 5]` 先变换成 `[14, 0, 10]`，再求前缀和：

```typescript
import { buffer, borrowRead, borrowWrite, read, write, release, close } from "std.resource"
import { slot, submit, planMap, resultBuffer, startScan } from "std.task"
fn positive(x: i32): i32 => x < 0 ? 0 : x * 2
const q = slot()
const input = buffer(3)
const w = borrowWrite(input)
write(w, 0, 7)
write(w, 1, -3)
write(w, 2, 5)
release(w)
parallel {
    submit(q, input)
    const mapped = resultBuffer(planMap(q, positive))
    defer close(mapped)
    submit(q, mapped)
    const sums = resultBuffer(startScan(q))
    defer close(sums)
    const r = borrowRead(sums)
    defer release(r)
    print(read(r, 0), read(r, 1), read(r, 2)) // 14 14 24
}
```

`defer close(mapped)` 只负责该代句柄；成功转出后不会关闭 `sums`。示例使用私有空槽。若槽可能已有待收投递，须检查 `status(submit(...))`，拒绝时仍由原持有者处理缓冲区。参见[重试与限时等待示例](../examples/audit.jx)、[四路基准](../examples/bench/audit.jx)和[并发安全验收记录](concurrency-audit.md)。

## 7. 严格 AOT

将以下代码保存为 `answer.jx`：

```typescript
function twice(x: i32): i32 {
    return x * 2;
}
print("JX", twice(21));
```

```sh
jx run answer.jx
jx build answer.jx -o ./answer
./answer
```

两种执行方式都应输出 `JX 42`。默认构建只需要已安装的 JX。自研后端的支持范围见[标量 JIT 和本机 ELF](#标量-jit-和本机-elf)。输出目录须已存在，已有文件不会被覆盖。

### Rust 参考后端

需要复现旧版构建行为时，运行 `jx build answer.jx --backend=rust -o ./answer-rust`，再执行 `./answer-rust`。请为参考产物使用不同路径，便于对照。

参考后端需要 `rustc`、`x86_64-unknown-linux-musl` 目标标准库及链接工具。它共用 JX 前端，生成有类型的 Rust 代码并链接静态 musl。两种后端的产物运行时都不依赖 JX、Rust 或源码。

- **支持**：多个 `.jx` 模块、具名结构体、`i32`、`i64`、`bool`、`string`（内部用 `Rc<str>`）及由这些类型组成的定长、动态和嵌套数组。支持局部类型推断、按调用点推断函数参数和返回值、静态递归与相互递归、分支、循环、数组及字符串操作、检查溢出的整数算术（除法除外）。数组字面量须有一致的元素类型；空数组字面量需要能从声明等上下文确定元素类型，例如 `let a: i32[] = [];`。
- **约束**：变量推断出的类型不能在之后赋值时改变；三元表达式两支需要统一的类型，可以是共同的父类或显式指定的接口。条件必须是 `bool`，索引与切片端点必须是 `i32`。函数可访问定义模块的顶层绑定。需要反复赋值 `[]` 时应显式标注数组类型，不能只靠先前值的推断类型。对于嵌套数组，`[row]` 中的 `row` 即使是 `i32[]`，也不会自动约束外层数组。若希望 `rows[0] = [1]` 写入可扩容的行，请明确标注 `rows: [i32[]; 1]`，或先把新行声明为 `i32[]` 再写入。严格 AOT 无法证明约束时会拒绝该写入。无待执行清理、可确定目标且返回类型一致的直接或相互尾递归会编译成循环。非尾递归使用原生栈，未使用清理的严格 AOT 程序没有 VM 的 1024 层检查；深层遍历建议用循环。共享对象按每个引用展开显示，打印整个对象图可能产生大量输出。
- **不支持**：动态对象、浮点签名与数组、显式数值转换外的浮点字面量和内置除法、`null`、无法推断出完整静态签名的函数、隐式收窄或隐式字符串拼接。即使代码在未执行的分支里，也要通过静态检查。遇到不支持的代码直接报错，不回退到 VM，不留下残缺的输出文件。

完整 ECMAScript、Node.js API、嵌套接口闭包、完整语言的热点 JIT、混合 AOT、挂起帧跨线程迁移与完整标准库不属于当前版本的能力。
