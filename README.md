<div align="center">
  <img src="assets/jx-mascot.jpg" alt="JX 吉祥物：系着 JX 围巾、托着代码符号的麋鹿" width="220" />

# JX

**三面合围，一侧留白 · Three Sides Enclosed, One Open**

</div>

JX 是一门独立的编程语言，面向系统工具、并发服务和计算任务。它以 JavaScript 的常用写法为起点，按需保留、裁剪和扩展，并借鉴其他语言的类型、错误处理与资源管理机制。目标是用同一套运行时执行动态脚本，把能静态确定的代码编译为原生机器码。

> **MVP · Linux x86-64**：当前源码只接受 `.jx` 源文件，可用交互式 REPL，并把静态子集编译为独立的 Linux 可执行文件。完整兼容 ECMAScript 或 Node.js 不是设计目标。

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

## 更新 JX CLI

从 0.1.1 开始，手动安装的 Linux x86-64 版可以自更新。`v0.1.0` 不含这个命令，首次升级需从 [Releases](https://github.com/12Tall/JX/releases) 下载新版或从源码构建。

```sh
jx update --check    # 只请求最新稳定版的校验清单，不下载程序
jx update            # 有更高版本时才安装
jx --version
```

自更新需要 `curl`、`sha256sum` 和安装目录写权限。建议放在自己管理的目录（如 `~/.local/bin`），包管理器安装的副本请通过原渠道升级。普通脚本执行不需要这两个工具。

JX 通过 HTTPS 获取官方 Release 的 `SHA256SUMS`，按清单版本下载对应二进制。通过 SHA256、ELF 架构和 `--version` 检查后，才在同一文件系统内原子替换当前程序。软链接本身不变。清单和程序来自同一发布源，校验和不是独立签名。

## 从脚本到原生程序

下面两个函数都返回较大的值。第一个接受动态输入；第二个明确了参数和返回类型，可以用严格 AOT 编译。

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

### 结构体与多文件模块

以下示例需要 JX `v0.1.3` 或更高版本。[geometry.jx](examples/modules/geometry.jx) 导出结构体 `Point`、构造函数 `point` 和计数器 `created`。[main.jx](examples/modules/main.jx) 通过相对路径导入它们，修改别名的字段，并读取最新计数：

```sh
"$jx" examples/modules/main.jx                       # 42 1 true
"$jx" build examples/modules/main.jx -o target/points
./target/points                                     # 42 1 true
```

当前源码在同一份 `.jx` 中支持动态对象字面量和具名 `struct`，可用 `fn` 或 `function` 声明函数。模块使用相对路径导入，拒绝循环依赖。详见[语法说明与操作手册](docs/manual.md)。

### v0.1.4 新特性与迁移

**不兼容变更**：JX 不再加载 `.js`，源文件及模块统一用 `.jx`。迁移时还需检查导入路径、整数溢出、布尔条件和字符串拼接。详见[操作手册](docs/manual.md)。

用默认参数、字段简写和解构声明即可完成对象构造与取值：

```typescript
struct Point { x: i32, y: i32 }
fn point(x: i32 = 0, y: i32 = x): Point { return Point { x, y }; }
const { x, y: height } = point(7);
print(`坐标：${x}, ${height}`); // 坐标：7, 7
```

[完整示例](examples/modules/unpack.jx)演示了导入别名 `import { pair as makePair } from "./pairs";` 和数组交换 `[a, b] = [b, a];`。还支持语句级 `i++`、`i--`。`==`、`!=` 是严格比较短写。条件必须为布尔值；字符串与其他类型拼接请用模板或 `String(value)`。

### MVP 的边界

- **语法**：UTF-8 源码、中文标识符、`let` / `const`、赋值、算术及其复合赋值、比较、`===` / `!==`、三元表达式、`print` 和 `console.log`。
- **位运算**：`i32` 支持 `&`、`|`、`^`、`~`、`<<`、`>>`、`>>>` 及相应复合赋值。移位次数限 0 到 31。可写 `0b1010`、`0o755`、`0xFF_FF` 和 `1_000_000`。见[标志位示例](examples/flags.jx)。
- **控制流**：顶层声明函数，支持多语句函数体、局部变量、块级作用域、`if` / `else`、`switch` / `case`、`while`、`do…while`、`for`、`break`、`continue` 和提前返回。返回表达式须与 `return` 同行。未标注返回类型的函数可用 `return;` 或自然结束，结果为 `undefined`。标注返回类型时必须保证所有路径返回值，`while` 和 `for` 按可能执行零次处理，`do…while` 至少执行一次。
- **数组与字符串**：支持定长数组 `[T; N]` 与动态数组 `T[]`（`.push(x)`、`.pop()`）、索引读写、复合赋值、`arr.length`。VM / AOT 使用共享引用语义，`const` 限制绑定重赋值而非元素修改；复合索引赋值的目标和下标只求值一次，越界报 `index out of bounds`。VM 拒绝产生循环引用的写入，共享数组持久保存元素类型与定长/动态约束（类型边界先完整验证再提交），接受有限整数浮点索引（含 `-0`），`.length` 与 `indexOf` 返回 `i32`。字符串支持 Unicode 标量值 `.length`、`s[i]`、`s.slice(start, end)`、`s.indexOf(sub)` 及严格 AOT `Rc<str>` 拼接与内容比较。解析类型/后缀链受 64 层深度保护，深层无环数组迭代格式化和释放。
- **文件与 REPL**：使用自研栈式字节码 VM。不再加载 `.js`。`.jx`、REPL 和 `-e` 的十进制整数字面量限于 `i32`，整数运算检查溢出。支持 `i32` / `int32`、`f64` / `float64`、`bool`、`string` 的运行时边界检查。
- **调用**：VM 复用返回类型相同的尾调用帧，普通调用深度上限为 1024。示例见 [相互尾递归](examples/tail.jx)。
- **严格 AOT**：`build` 共用 JX 前端，生成有类型的 Rust 代码并调用 `rustc` 链接 musl ELF。支持 `i32`、`bool`、字符串（`Rc<str>` 拼接、内容比较与 Unicode 标量方法）、定长数组 `[T; N]`、动态数组 `T[]`、局部类型推断、签名完整的函数、静态递归与相互递归、`if` / `switch` 分支和 `while` / `do…while` / `for` 循环。可将多个 `.jx` 模块和结构体编译进同一程序，函数可访问定义模块的顶层绑定。与 VM 一样，条件必须是 `bool`。不支持 `undefined`、浮点、除法或隐式类型拼接。不能编译时直接报错，不回退到 VM。
- **输出保护**：`-o` 必填，不覆盖已有文件。重复构建时请指定一个新路径。编译阶段需要 `rustc`，生成的程序运行时不需要 `rustc`、JX 或源文件。

运行 `cargo test --locked --offline` 可验证 CLI、异常输入、尾调用和 VM / 原生输出一致性。当前版本用于本机可信输入，没有不可信代码隔离能力。

## 与 Node.js 比较示例性能

先按上文构建 musl release，再准备 Python 3.11+ 和 Node.js。无需安装 Python 或 npm 包。

```sh
python3 tools/benchmark.py --runs 12 --json target/benchmark.json
```

| 任务 | JX | Node.js | 主要测量内容 |
| --- | --- | --- | --- |
| 问候与比较 | [hello.jx](examples/hello.jx) | 同一份源码 | 启动、解析和输出 |
| 带类型的函数 | [answer.jx](examples/answer.jx) | [answer.js](examples/node/answer.js) | 对照 VM、Node、AOT 编译、AOT 运行及编译加首次运行 |
| 递归 `fib(28)` | [fib.jx](examples/fib.jx) | 同一份源码 | 相同算法，1,028,457 次函数调用 |
| 百万步未标注循环 | [tail_loop.jx](examples/tail_loop.jx) | 同一份源码 | 相同 `while` 循环、相同输入 |
| 类型化循环 | [loop.jx](examples/loop.jx) | [tail_loop.jx](examples/tail_loop.jx) | 相同循环，JX 使用 `i32`；AOT 可能优化常量输入 |
| 百万步尾调用 | [tail.jx](examples/tail.jx) | [tail_loop.jx](examples/tail_loop.jx) | 相互尾调用与等价循环，实现不同，不能直接归因于引擎 |

严格 AOT 每轮都重新编译，再运行新产物。编译耗时包含 `rustc` 和链接；合计取每轮「编译 + 首次运行」之和的中位数，而不是两个中位数相加。不支持 AOT 的示例显示 `—`。

每个实现先跑一次校验，再轮换顺序、绑定同一逻辑核采样。每次新建进程，逐次检查退出状态和输出。报告给出包含启动和 I/O 的耗时中位数，不是常驻进程的稳态吞吐量。耗时波动不阻止发布，结果不正确则阻止。

## CI 与自动发布

[工作流](.github/workflows/ci.yml) 对分支推送和 PR 运行格式检查、Clippy、测试、musl 构建、示例对比及打包验证。实际数据见 [Actions 任务摘要](https://github.com/12Tall/JX/actions/workflows/ci.yml) 和 [GitHub Releases](https://github.com/12Tall/JX/releases)。

只有新推送的 `vX.Y.Z` 标签与 `Cargo.toml` 版本一致，且上述检查全部通过，才会发布对应提交。附件包括 Linux x86-64 musl 程序、保留执行权限并附带 `MANUAL.md` 的 `.tar.gz`、原始样本 `benchmark.json` 和 `SHA256SUMS`。

发布说明按标签提交的[公开验收清单](docs/roadmap.toml)和本次 [CLI 测试](tests/cli.rs)生成。每个键对应一个测试名，通过才计入进度。第一个未完成阶段的剩余项自动列为下一阶段计划。新目标只需加入清单，无需手改历史 Release。

## 后续设计方向

以下为完整目标，不是 MVP 已实现的功能清单。JIT、混合 AOT、并发调度与完整标准库仍待实现。

| 领域 | 目标 |
| --- | --- |
| 语言 | 可选静态类型、Unicode、泛型、闭包、空值检查、`try/catch`、双变量错误处理与 `defer` |
| 执行 | 自研 VM、GC、调度器与 JIT，支持尾调用、静态编译、混合 AOT 及按需裁剪 |
| 并发 | 标准异步与显式协程分开，借助轻量任务、独立执行域、原生线程和进程并行工作 |
| 系统 | POSIX 风格接口、直接 C ABI、位域、紧凑布局，以及受检查的底层内存操作 |
| 标准库 | [标准库与数学库路线图](docs/stdlib-plan.md)：从文件 I/O 与基础数学起步，逐步提供 JSON、Protobuf、网络、RPC 和可选科学计算 |

[JX 设计纲要](docs/design.md) · [语言设计取舍清单](docs/language-choices.md) · [标准库与数学库计划](docs/stdlib-plan.md)

## 平台与实现路线

先用 Rust 和 musl 在本机 Linux x86-64 上验证语言核心和运行时。后续目标是用 JX 编译自身，让核心逐步脱离 libc，并支持面向 Windows 等平台及其他 CPU 架构的交叉编译。

## 吉祥物

JX 的吉祥物结合了奇美拉与麋鹿的形象。鹿角像一对留有开口的花括号。「三面合围」指类型、内存与资源生命周期的约束；「一侧留白」指开发者仍可选择动态脚本、静态编译或显式的原生接口。

## 许可证

待定。
