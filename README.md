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

## 预览格式化与类型推断

当前源码提供 `jx fmt`（正式版 v0.1.4 尚未包含）。默认只预览，按原文件行列列出原因和修改前后内容。先在自己的 `.jx` 文件上查看差异，再决定是否写入：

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
jx update            # 有更高版本时才安装
jx --version
```

自更新需要 `curl`、`sha256sum` 和安装目录写权限。建议放在自己管理的目录（如 `~/.local/bin`），包管理器安装的副本请通过原渠道升级。普通脚本执行不需要这两个工具。

JX 通过 HTTPS 获取官方 Release 的 `SHA256SUMS`，按清单版本下载对应二进制。通过 SHA256、ELF 架构和 `--version` 检查后，才在同一文件系统内原子替换当前程序。软链接本身不变。清单和程序来自同一发布源，校验和不是独立签名。

## 从脚本到原生程序

下面两个函数都返回较大的值。第二个明确了参数和返回类型，正式版 v0.1.4 即可严格编译。当前源码也能从第一个函数的整数调用中推断类型。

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

### 当前源码：简洁语法（尚未发布）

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

`for in` 遍历数组、字符串或整数区间；先写元素，需要索引时再加一个名字。单层解构也可以直接用在循环和函数参数中。见[遍历示例](examples/iteration.jx)。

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

[完整示例](examples/modules/unpack.jx)演示了导入别名 `import { pair as makePair } from "./pairs";` 和数组交换 `[a, b] = [b, a];`。还支持语句级 `i++`、`i--`。`==`、`!=` 是严格比较短写。条件必须为布尔值；字符串与其他类型拼接请用模板或 `String(value)`。

### MVP 的边界

- **语法**：UTF-8 源码、中文标识符、`let` / `const`、赋值、算术及其复合赋值、比较、`===` / `!==`、三元表达式、`print` 和 `console.log`。
- **位运算**：`i32` 支持 `&`、`|`、`^`、`~`、`<<`、`>>`、`>>>` 及相应复合赋值。移位次数限 0 到 31。可写 `0b1010`、`0o755`、`0xFF_FF` 和 `1_000_000`。见[标志位示例](examples/flags.jx)。
- **控制流**：顶层声明函数，支持多语句函数体、局部变量、块级作用域、`if` / `else`、`switch` / `case`、`while`、`do…while`、`for`、`break`、`continue` 和提前返回。返回表达式须与 `return` 同行。未标注返回类型的函数可用 `return;` 或自然结束，结果为 `undefined`。标注返回类型时必须保证所有路径返回值，`while` 和 `for` 按可能执行零次处理，`do…while` 至少执行一次。
- **数组与字符串**：支持定长数组 `[T; N]` 与动态数组 `T[]`（`.push(x)`、`.pop()`）、索引读写、复合赋值、`arr.length`。VM / AOT 使用共享引用语义，`const` 限制绑定重赋值而非元素修改；复合索引赋值的目标和下标只求值一次，越界报 `index out of bounds`。VM 拒绝产生循环引用的写入，共享数组持久保存元素类型与定长/动态约束（类型边界先完整验证再提交），接受有限整数浮点索引（含 `-0`），`.length` 与 `indexOf` 返回 `i32`。字符串支持 Unicode 标量值 `.length`、`s[i]`、`s.slice(start, end)`、`s.indexOf(sub)` 及严格 AOT `Rc<str>` 拼接与内容比较。解析类型/后缀链受 64 层深度保护，深层无环数组迭代格式化和释放。
- **文件与 REPL**：使用自研栈式字节码 VM。不再加载 `.js`。`.jx`、REPL 和 `-e` 的十进制整数字面量限于 `i32`，整数运算检查溢出。支持 `i32` / `int32`、`f64` / `float64`、`bool`、`string` 的运行时边界检查。
- **调用**：VM 复用返回类型相同的尾调用帧，普通调用深度上限为 1024。示例见 [相互尾递归](examples/tail.jx)。
- **严格 AOT**：`build` 共用 JX 前端，生成有类型的 Rust 代码并调用 `rustc` 链接 musl ELF。支持 `i32`、`bool`、字符串（`Rc<str>` 拼接、内容比较与 Unicode 标量方法）、定长数组 `[T; N]`、动态数组 `T[]`、局部类型推断、函数参数和返回值的调用点推断、静态递归与相互递归、`if` / `switch` 分支和 `while` / `do…while` / `for` 循环。可将多个 `.jx` 模块和结构体编译进同一程序，函数可访问定义模块的顶层绑定。与 VM 一样，条件必须是 `bool`。不支持 `undefined`、浮点、除法或隐式类型拼接。不能编译时直接报错，不回退到 VM。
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

共 20 个用例，其中 18 个还测量严格 AOT。后 14 个综合用例的期望输出由[独立 Python 算法](tools/test_benchmark.py)核验，参考计算不计时。`benchmark.json` 的 `same_source` 和 `features` 分别说明是否共用源码、主要涉及哪些语言特性，不代表精确的代码覆盖率。多语标签只对基本多文种平面内的文字操作索引，避免把 JX 的 Unicode 标量和 Node 的 UTF-16 码元混为一谈。交互按键、命令补全、更新和错误路径由专项测试验证，不纳入正常计算耗时。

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
