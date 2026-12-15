<div align="center">
  <img src="assets/jx-mascot.jpg" alt="JX 吉祥物：系着 JX 围巾、托着代码符号的麋鹿" width="220" />

# JX

**三面合围，一侧留白 · Three Sides Enclosed, One Open**

</div>

JX 是一门以 JavaScript 语法为基础的语言，也是一个面向系统工具、并发服务和计算任务的独立运行时。目标是让同一个项目既能直接运行动态脚本，也能把类型明确的代码编译为原生机器码。

> **MVP · Linux x86-64**：目前可以直接执行一小部分 JavaScript 和 JX、使用交互式 REPL，并把静态子集编译为独立的 Linux 可执行文件。尚不兼容完整 ECMAScript 或 Node.js。

## 快速开始

需要 Rust 1.88+、Cargo、本机链接器和 musl 目标标准库。JX 不依赖第三方 Rust 包。若使用 rustup，首次安装目标后即可离线构建：

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --release --locked --offline --target x86_64-unknown-linux-musl
jx=./target/x86_64-unknown-linux-musl/release/jx

"$jx" examples/hello.js             # 你好，世界！ 和 42
"$jx" run examples/answer.jx        # JX 42
"$jx" -e 'print(6 * 7)'             # 42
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

### MVP 的边界

- **语法**：UTF-8 源码、中文标识符、`let` / `const`、赋值、算术、比较、`===` / `!==`、三元表达式、`print` 和 `console.log`。函数在顶层声明，函数体目前只支持一条 `return 表达式`。
- **文件与 REPL**：使用自研栈式字节码 VM。`.js` 的数字使用浮点表示，不能标注类型；`.jx`、REPL 和 `-e` 的十进制整数字面量限于 `i32`。支持 `i32` / `int32`、`f64` / `float64`、`bool`、`string` 的运行时边界检查。
- **调用**：VM 复用返回类型相同的尾调用帧，普通调用深度上限为 1024。示例见 [相互尾递归](examples/tail.jx)。
- **严格 AOT**：`build` 共用 JX 前端，生成有类型的 Rust 代码并调用 `rustc` 链接 musl ELF。支持 `i32`、`bool`、字符串常量、局部类型推断和签名完整的函数。只允许调用已定义的非递归函数，不支持捕获全局变量、浮点、除法或字符串拼接。不能编译时直接报错，不回退到 VM。
- **输出保护**：`-o` 必填，不覆盖已有文件。重复构建时请指定一个新路径。编译阶段需要 `rustc`，生成的程序运行时不需要 `rustc`、JX 或源文件。

运行 `cargo test --locked --offline` 可验证 CLI、异常输入、尾调用和 VM / 原生输出一致性。当前版本用于本机可信输入，没有不可信代码隔离能力。

## 与 Node.js 比较示例性能

先按上文构建 musl release，再准备 Python 3.11+ 和 Node.js。无需安装 Python 或 npm 包。

```sh
python3 tools/benchmark.py --runs 12 --json target/benchmark.json
```

| 任务 | JX | Node.js | 主要测量内容 |
| --- | --- | --- | --- |
| 问候与比较 | [hello.js](examples/hello.js) | 同一份 JS | 启动、解析和输出 |
| 带类型的函数 | [answer.jx](examples/answer.jx) | [answer.js](examples/node/answer.js) | VM 和预编译程序分别对照 Node，编译耗时单列 |
| 递归 `fib(28)` | [fib.js](examples/fib.js) | 同一份 JS | 相同算法，1,028,457 次函数调用 |
| 百万步奇偶判断 | [tail.jx](examples/tail.jx) | [tail.js](examples/node/tail.js) | 相互尾调用与等价循环，实现不同，不能直接归因于引擎 |

每个实现先跑一次校验，再轮换顺序、绑定同一逻辑核采样。每次新建进程，逐次检查退出状态和输出。报告给出包含启动和 I/O 的耗时中位数，不是常驻进程的稳态吞吐量。耗时波动不阻止发布，结果不正确则阻止。

## CI 与自动发布

[工作流](.github/workflows/ci.yml) 对分支推送和 PR 运行格式检查、Clippy、测试、musl 构建、示例对比及打包验证。实际数据见 [Actions 任务摘要](https://github.com/12Tall/JX/actions/workflows/ci.yml) 和 [GitHub Releases](https://github.com/12Tall/JX/releases)。

只有新推送的 `vX.Y.Z` 标签与 `Cargo.toml` 版本一致，且上述检查全部通过，才会发布对应提交。附件包括 Linux x86-64 musl 程序、保留执行权限的 `.tar.gz`、原始样本 `benchmark.json` 和 `SHA256SUMS`。

发布说明按标签提交的[公开验收清单](docs/roadmap.toml)和本次 [CLI 测试](tests/cli.rs)生成。每个键对应一个测试名，通过才计入进度。第一个未完成阶段的剩余项自动列为下一阶段计划。新目标只需加入清单，无需手改历史 Release。

## 后续设计方向

以下为完整目标，不是 MVP 已实现的功能清单。JIT、混合 AOT、并发调度与完整标准库仍待实现。

| 领域 | 目标 |
| --- | --- |
| 语言 | 可选静态类型、Unicode、泛型、闭包、空值检查、`try/catch`、双变量错误处理与 `defer` |
| 执行 | 自研 VM、GC、调度器与 JIT，支持尾调用、静态编译、混合 AOT 及按需裁剪 |
| 并发 | 标准异步与显式协程分开，借助轻量任务、独立执行域、原生线程和进程并行工作 |
| 系统 | POSIX 风格接口、直接 C ABI、位域、紧凑布局，以及受检查的底层内存操作 |
| 标准库 | 内置 JSON、Protobuf，分阶段提供网络、HTTP 和 RPC 能力 |

[阅读 JX 设计纲要](docs/design.md) · 语言语义、内存安全、执行策略、平台边界与验证方法

## 平台与实现路线

先用 Rust 和 musl 在本机 Linux x86-64 上验证语言核心和运行时。后续目标是用 JX 编译自身，让核心逐步脱离 libc，并支持面向 Windows 等平台及其他 CPU 架构的交叉编译。

## 吉祥物

JX 的吉祥物结合了奇美拉与麋鹿的形象。鹿角像一对留有开口的花括号。「三面合围」指类型、内存与资源生命周期的约束；「一侧留白」指开发者仍可选择动态脚本、静态编译或显式的原生接口。

## 许可证

待定。
