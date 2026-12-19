# 07-D1 · 用 JX 解析 JX 源码

[词法器](../compiler/lexer.jx)和[语法分析器](../compiler/parser.jx)用 JX 实现。用开发版 VM 运行[文件入口](../compiler/main.jx)，可分析前端自身或任意单个文件。

## 从文件开始

在仓库根目录执行以下命令。示例中的 `jx` 需要包含开发版的 `std.unicode` 模块。

```sh
jx check compiler/main.jx
jx run compiler/main.jx -- examples/scalar.jx examples/modules/unpack.jx
jx run compiler/main.jx -- compiler/lexer.jx compiler/parser.jx compiler/main.jx
```

第二条命令输出两行。词法单元数不含结束标记，节点数包含根节点。

```text
examples/scalar.jx 64 tokens 53 nodes
examples/modules/unpack.jx 88 tokens 49 nodes
```

每个输入最多 1 MiB，按 UTF-8 读取。入口只解析指定文件，不解析其导入目标，也不执行输入代码。读取或解析失败时，错误写到标准错误，继续处理其他文件，最终退出码为 1。

## 在内存中遍历语法树

将下例放在仓库根目录运行。子节点的编号小于父节点，因而可以从头到尾遍历数组，先处理操作数，再处理运算符。

```jx
import { parse } from "./compiler/parser"

const tree = parse("const n = 1 + 2 * 3")
if tree.message == "" {
    for node in tree.nodes {
        if node.kind == "Binary" {
            const op = tree.tokens[node.at]
            print(op.value, op.line, op.col)
        }
    }
} else {
    print(tree.line, tree.col, tree.message, tree.incomplete)
}
```

先输出 `* 1 17`，再输出 `+ 1 13`。表达式的结构如下。

```text
Program
└── Define  const
    ├── Name  n
    └── Binary  +
        ├── Number  1
        └── Binary  *
            ├── Number  2
            └── Number  3
```

| 返回值 | 约定 |
| --- | --- |
| `lex(source)` | 返回 `Scan`。成功时最后一个词法单元是 `End` |
| ├─ `tokens` | `Word`、`Number`、`RadixInt`、`Text`、`Template`、`Symbol` 和 `End` |
| ├─ `value` | 数值去除分隔符，指数统一为小写，进制整数保存为无符号 32 位数的十进制文本。字符串和模板段已解码 |
| ├─ `tail` | 仅模板最后一段为真。每个插值保留右花括号，嵌套模板独立跟踪深度 |
| └─ `line, col, endLine, endCol` | 行列从 1 开始，按 Unicode 标量计数，终点不含。CRLF 算一个换行 |
| `parse(source)` | 返回 `Tree`。用 `nodes[root]` 取得 `Program` |
| ├─ `children` | 按源码顺序保存子节点编号。直接调用的名称由调用节点标记，方法调用的首个子节点为接收者 |
| ├─ `at, pos` | 都是词法单元下标。`at` 指向语法标记，`pos` 用于诊断。分组保留内部运算符，诊断位置移到左括号 |
| └─ `start, end` | 词法单元区间，含起点、不含终点。空程序为 `[0, 0)`。空白和注释不生成节点 |
| 两种结果的错误字段 | 成功时 `message` 为空。失败时给出首错的行、列、消息和 `incomplete` 续行标志，清空词法单元和节点，失败树的 `root` 为 -1 |

语法分析先扫描整个输入，再处理声明、类型、解构、表达式和控制流。前缀、中缀、后缀和条件表达式按优先级组合。表达式递归深度和树高分别受限，长属性链也会触发限制。

## Unicode 支持

`std.unicode` 提供以下基础函数。VM 和 Rust 后端使用各自构建工具链的 Unicode 表。Linux x86-64 自研后端和实验自举后端已支持 `utf8Length`、`utf8ByteAt`。

| 函数 | 行为 |
| --- | --- |
| `isAlphabetic(s)` | 非空且每个标量都满足字母属性 |
| `isAlphanumeric(s)` | 非空且每个标量都是字母或数字 |
| `isWhitespace(s)` | 非空且每个标量都是空白 |
| `utf8Length(s)` | 返回 UTF-8 字节数。[JX 格式化工具](jx-formatter.md)用它检查输出能否再次读入 |
| `utf8ByteAt(s, i)` | 按从零开始的字节偏移返回 0 到 255 的 `i32`。负数或到达末尾时报错。字符串索引 `s[i]` 仍按 Unicode 标量读取 |
| `quoteChar(s)` | 单个标量转成带单引号的诊断文本，转义控制字符。空串或多个标量报错 |

## 对照范围与限制

[直接对照](../src/syntax/frontend_tests.rs)把相同输入分别交给 Rust 和运行在 VM 里的 JX。逐项比较前端自身源码的词法单元、值、模板尾标志和起止位置。

结构对照使用有序遍历、子节点数、块边界和诊断位置，覆盖分组、优先级、调用、索引、模板、函数和分支。80 条错误输入核对首错和续行标志。失败时检查没有部分结果。

[命令行测试](../tests/cli/frontend.rs)检查父子关系、源码区间、文件失败和重复运行。开发版在 Linux x86-64 调试版和静态 musl 版上均解析了前端、示例和标准库的 125 个文件。

```sh
cargo test --locked --offline --bin jx -- syntax::frontend_tests
cargo test --locked --offline --test cli -- frontend::
```

当前 AST 保留类、闭包、泛型、解构和循环等源码结构。[自举编译器](selfhost.md)已对部分语法实现模块链接、名称解析和字节码生成，也能为标量、字符串、嵌套数组、结构体、类和接口生成 Linux x86-64 ELF。

自举编译器在收集模块符号前[实例化本地泛型类](selfhost.md#泛型类)，在生成指令时分析[闭包捕获](selfhost.md#函数值与闭包)。完整类型推断与借用检查仍由 Rust 编译器负责。

默认 `jx run`、`jx check` 和 `jx build` 仍走 Rust 前端。[早期词法子集](lexer-bootstrap.md)与统计工具沿用原约定。完整自举的验收见[路线图](v0.3.0-plan.md)。
