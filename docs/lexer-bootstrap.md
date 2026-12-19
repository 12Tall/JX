# 03-D1 与 03-D2 · 用 JX 扫描源码

[JX 扫描器](../examples/modules/lexer.jx)接收内存中的源码，返回词法单元或第一个错误。

03-D1 固定参照和输入，03-D2 在 VM 和 Linux x86-64 独立 ELF 上对照结果。03-E1 将扫描结果写入[源码统计报告](file-tools.md#03-e1-源码统计工具)。

## 运行示例

在仓库根目录执行以下命令。[示例](../examples/lexer.jx)先扫描两行中文源码，再扫描故意写错的 `x = 1__0`。两次执行都应看到 `tokens 8`，随后在第 1 行第 6 列报告数字分隔符错误。

```sh
jx check examples/lexer.jx
jx run examples/lexer.jx
work=$(mktemp -d)
jx build examples/lexer.jx -o "$work/lexer"
env -i "$work/lexer"
```

从 `examples/` 下的脚本导入 `import { lex } from "./modules/lexer"`。调用 `const result = lex(source)` 后，先检查 `result.message`。

| 字段 | 成功 | 失败 |
| --- | --- | --- |
| `message` | 空串 | 首错消息。超出首轮支持范围时为 `outside lexer subset` |
| `tokens` | 按源码顺序排列的 `Token[]`，末项是 `End` | 空数组，避免把错误前的内容计入报告 |
| `line`、`col` | 均为 0 | 报错位置，从 1 开始 |
| `incomplete` | `false` | 本批仅未闭合的块注释为 `true` |

每个 `Token` 的 `kind` 和 `value` 分别为类别和解码值。范围从 `line`、`col` 起，到 `endLine`、`endCol` 前结束。空输入也成功，唯一的 `End` 位于第 1 行第 1 列。

## 对照哪个入口

现有[语法分析器](../src/syntax.rs)先调用 [`lexer::lex`](../src/lexer.rs)，再解析词法单元。参照测试停在第一步，因此可以单独测试 `1..3` 等片段。格式化器的旧运算符迁移模式不参与对照。

| 工作 | Rust 参照 | JX 实现 |
| --- | --- | --- |
| 读取与前瞻 | `Lexer::bump`、`take`、`Peekable<Chars>` | 用 [`split(source, "")`](../src/stdlib/string.jx) 得到 `string[]`。用 `i32` 游标，先检查边界再取当前及后续标量 |
| 分类 | `token` 按字符分支，关键字和名称同属 `Word` | 用 `if`、循环和字符串相等判断。先对单个标量调用 `isAscii`，通过后才用 `codeAt(ch, 0)` |
| 位置 | `Pos` 和 `Token` 的结束位置 | 游标从 0 开始，行列从 1 开始。每次消费标量都更新位置，包括注释和引号。前瞻不移动位置 |
| 值 | `number`、`digits`、`string` | 保留十进制文本，去掉数字分隔符。字符串按转义规则解码。用原始输入计算跨度 |
| 结果 | `Result<Vec<Token>>` 或 `Error` | 用类和动态数组保存词值和位置。首错立即停止，丢弃此前的统计，单独记录消息、位置和 `incomplete` |
| 验证 | Rust 单元测试直接调 `lex` | 先用 `jx check` 检查扫描程序，再用 VM 与 Linux x86-64 默认 ELF 运行。同一组待扫描的源码作为数据传入 |

独立 ELF 每次按字符串下标取值都要从头扫描。这里先拆成标量数组，再用游标前瞻。长词按两半递归拼接，避免逐字符复制整个前缀。标量和词法单元都驻留内存，扩大输入上限前还需测量峰值占用。

下例验证单行中的列号、边界前瞻和记录存储。直接调用 `codeAt("a甲", 0)` 会因整串含非 ASCII 字符而失败。先拆分再判断，可保留中文和表情符号的位置。

```jx
import { split } from "std.string"
import { isAscii, codeAt } from "std.ascii"

class Mark(col: i32, code: i32, next: string)
const chars = split("a甲🙂", "")
const marks: Mark[] = []
for ch, i in chars {
    const code = isAscii(ch) ? codeAt(ch, 0) : -1
    const after = i + 1 < chars.length ? chars[i + 1] : ""
    marks.push(Mark(i + 1, code, after))
}
for item in marks { print(item.col, item.code, item.next.length) }
```

保存为 `probe.jx`，按以下顺序验证。两次执行均应依序输出三行 `1 97 1`、`2 -1 1`、`3 -1 0`。

```sh
jx check probe.jx
jx run probe.jx
jx build probe.jx -o probe
env -i ./probe
```

## 03-D2 对照范围

| 类别 | 首轮选取的规则 |
| --- | --- |
| `Word` | ASCII 字母、`_` 或 `$` 开头，后续还允许 ASCII 数字。保留原文 |
| `Number` | 十进制整数，`_` 必须夹在两个数字之间。负号单列为符号。遇到 `1..3` 得到 `1`、`..`、`3` |
| `Text` | 单、双引号。允许中文、非 BMP 标量和组合字符，保留原序。反斜杠可转义 `n`、`t`、`r`、反斜杠和两种引号 |
| `Symbol` | `( ) { } [ ] , ; : = == != + - * / .. ...`。优先匹配较长符号，识别注释后再考虑除号 |
| 跳过 | 空格、制表符、换行、`//` 至行尾、`/*` 至首个 `*/`。块注释不嵌套 |
| `End` | 成功时追加一次，起点和终点均为最终游标位置。空输入也有这一项 |

每个标量占一列，制表符也占一列。LF、单独 CR、U+2028 和 U+2029 换行。CRLF 在 LF 处换行一次。普通字符串遇到裸 CR 或 LF 报错，U+2028 和 U+2029 则保留为内容并更新行号。

成功时逐项比较类别、值、起点和结束位置（不含），包括 `End`。失败时只比较首错行列、原消息和 `incomplete`。非法数字分隔符指向下划线，非法转义指向起始引号，未闭合块注释指向斜杠且标记为未完成。

[参照样例表](../tests/fixtures/lexer.rs)包含 8 组成功和 9 组失败输入。样例覆盖 `===`、`!==` 的替代建议，也验证了 `e` 与 U+0301 组合时占两列。

[Rust 单元测试](../src/lexer/bootstrap_tests.rs)和 [JX 命令行测试](../tests/cli/bootstrap.rs)共用这份表。后者通过参数保留原始换行和转义，另测长词、子集边界和示例。

```sh
cargo test --locked --offline --bin jx -- lexer::bootstrap_tests
cargo test --locked --offline --test cli -- bootstrap::
cargo test --locked --offline --test cli -- text_bytes:: stdlib::ascii_ file_tools::line_count_example
```

## 03-E1 如何统计

沿用 [C3 两行样例](../examples/file_lines.jx)的 26 字节预算。输入为 `print("甲")\nprint("乙")\n`，其中两个 `\n` 各表示一个 LF。共 22 个 Unicode 标量。

| 每行的词法单元 | 值 | 起始列 | 结束列（不含） |
| --- | --- | --- | --- |
| `Word` | `print` | 1 | 6 |
| `Symbol` | `(` | 6 | 7 |
| `Text` | 第 1 行为甲，第 2 行为乙 | 7 | 10 |
| `Symbol` | `)` | 10 | 11 |

两个 LF 后，`End` 在第 3 行第 1 列。报告行数沿用 C3 的 LF 计数，非空尾段另算一行。单独 CR 等可改变词法位置，报告行数仍按 LF 规则计算。词法单元总数只加以下四类。

| 输入 | 行数 | 总数 | Word | Number | Text | Symbol |
| --- | --- | --- | --- | --- | --- | --- |
| 两行样例 | 2 | 8 | 2 | 0 | 2 | 4 |
| 空文件 | 0 | 0 | 0 | 0 | 0 | 0 |
| `1..3` 无尾换行 | 1 | 3 | 0 | 2 | 0 | 1 |

E1 先检查读取和 UTF-8 解码，再扫描，全部成功后才新建报告。词法失败时在标准错误中给出首错位置和原因，返回非零状态，不输出部分统计，保留已有文件。

## 早期词法子集的边界

下表记录 03-D2 的缺口。[07-D1 的 JX 前端](frontend.md)已单独实现 Unicode 分类、数值、复合符号、模板和语法树。以下限制仍适用于本页示例。

| 范围 | 后续工作 |
| --- | --- |
| Unicode | Rust 对名称使用 `is_alphabetic`、`is_alphanumeric`，空白使用 `is_whitespace`。当前标准库缺少等价属性查询，需对齐 Unicode 版本和分类表 |
| 数值与符号 | 补齐带小数点、指数、进制前缀的字面量和剩余复合符号。逐项验证文本正规化、无符号 32 位边界及报错位置 |
| 模板 | 维护插值栈和花括号深度，区分模板文本、表达式和嵌套模板，核对未完成输入与 REPL 续行 |
| 工具链 | 后续将词法结果接入语法分析、格式化迁移与诊断，再按 [07-D1](v0.3.0-plan.md) 对照 AST。完整自举还需连续两代编译器通过同一验收集 |

中文标识符在现有 JX 中合法，首轮扫描器会报告超出子集。小数、指数、进制前缀、模板和未支持的复合符号也会停止扫描。非法 UTF-8 由读取层处理。

字符串和注释允许任意 Unicode 标量，仍需遵守引号、换行和转义规则。在它们之外，U+1F600 至 U+1F64F 对照 Rust 报意外字符。其他非 ASCII 字符除已支持的换行外，一律报超出子集。

ASCII 控制字符在字符串和注释之外也只识别已列出的空白。其余控制字符统一报超出子集，诊断不会原样输出控制字符。
