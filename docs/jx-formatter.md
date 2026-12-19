# 07-D2 · 用 JX 格式化源码

[命令行入口](../compiler/fmt.jx)负责文件读写，[排版模块](../compiler/formatter.jx)使用 [JX 前端](frontend.md)提供的词法单元和语法树。输入代码及其依赖不会执行。

## 先预览，再检查

可以按[原生自举步骤](selfhost.md#只复验原生编译器)生成独立的 `fmt`。把下面命令中的 `jx run compiler/fmt.jx --` 换成生成的 `fmt` 路径即可。运行该程序无需种子 VM 或 Rust。

在仓库根目录使用开发版 Linux x86-64 VM。以下命令在临时目录中练习，保留仓库文件。

```sh
work=$(mktemp -d)
printf 'fn 加(x:i32,y:i32){\nreturn x+y;\n}\nprint(加(1,2));\n' > "$work/add.jx"
jx run compiler/fmt.jx -- "$work/add.jx"
jx run compiler/fmt.jx -- "$work/add.jx" --out "$work/preview.jx"
jx run compiler/fmt.jx -- "$work/preview.jx" --check
jx run compiler/fmt.jx -- "$work/add.jx" --write
jx run compiler/fmt.jx -- "$work/add.jx" --write
```

预览输出如下。检查另存的文件应静默成功。第一次写回报告 `written`，第二次报告 `no changes`，文件标识保持不变。

```jx
fn 加(x: i32, y: i32) {
    return x + y
}
print(加(1, 2))
```

一次处理一个 UTF-8 编码的 `.jx` 文件。输入和格式化结果分别限 1 MiB。以下四种输出方式互斥。

| 模式 | 结果 |
| --- | --- |
| 默认 | 将完整源码写到标准输出，不额外添加换行。预览时不要把标准输出重定向到输入文件 |
| `--check` | 无改动时退出码为 0。有差异时报告首处行列和 `needs formatting`，退出码为 1，文件保持不变 |
| `--out NEW.jx` | 用 `writeTextNew` 排他新建。目标已存在时报告 `AlreadyExists`，保留原内容 |
| `--write` | 比较原文后写回。内容未变时跳过替换，避免修改时间和文件标识变化 |

`--fix` 和 `--migrate` 可分别使用或同时启用。选项错误返回 2。读取、排版或写入失败返回 1。诊断写到标准错误。行列从 1 开始，列按 Unicode 标量计数。

| 选择 | 规则 |
| --- | --- |
| 默认 | 四个空格缩进，调整符号间距，省略可安全删除的语句末尾分号。保留数值拼写、字符串、模板、注释和换行序列 |
| `--fix` | 清理解析器忽略的空语句。保留数组类型和循环头的分号、空控制体及影响条件边界的分号 |
| `--migrate` | 把函数声明的 `function` 改为 `fn`，将比较运算符 `===`、`!==` 改为 `==`、`!=`。模板插值中的运算符也会迁移 |

输入含旧比较运算符时，需显式指定 `--migrate`。即使运算符会缩短，错误位置仍按原文计算。注释和字面文本中的同形字符不会被替换。

原有 [`jx fmt`](manual.md#格式化纠错与类型展示) 仍由 Rust 实现。逐行差异预览、交互选择、类型提示和结构体迁移建议仍使用该入口。两个入口的预览显示方式不同，排版结果按文件内容对照。

## 在 JX 中使用

在仓库根目录创建脚本，导入 `format(source, fix, migrate)`。后两个参数均默认为 `false`。成功时 `message` 为空，失败时 `text` 为空，解析错误保留原始位置及续行标志。

```jx
import { format } from "./compiler/formatter"

const result = format("function eq(x){return x===0;}", false, true)
if result.message == "" { print(result.text) }
else { print(result.line, result.col, result.message, result.incomplete) }
```

运行后输出 `fn eq(x) { return x == 0 }`。纯文本接口不读写文件。文件大小限制由命令行入口检查。

## 如何验证结果

1. [词法器](../compiler/lexer.jx)记录每个词法单元在原文中的标量区间 `[start, end)`。保留注释、空行和字面量的原始拼写。
2. [语法分析器](../compiler/parser.jx)标记分号用途、泛型尖括号、一元运算符和需要空格的语法位置。歧义控制体优先尝试单语句解析。
3. 排版后如有变化，重新解析，核对词法值、行边界、语法角色、节点类型、定位标记和子节点顺序。再排版一次，结果须逐字节相同。
4. 通过检查后才交给输出模式处理。写回使用 [原文核对与文件替换](file-tools.md#开发版核对原文后替换文件)。写回依赖 Linux 的 `/proc/self/fd`。避免与其他写入者同时编辑。

[命令行测试](../tests/cli/jx_formatter.rs)在临时目录中对照 Rust 格式化结果，复验重复运行、错误位置和文件保护。以下命令不改写示例文件。

```sh
cargo test --locked --offline --bin jx -- syntax::frontend_tests
cargo test --locked --offline --test cli -- jx_formatter:: frontend:: formatter::
jx run compiler/fmt.jx -- compiler/formatter.jx
```

## 原生格式化工具验收

对 `compiler`、`examples` 与 `src/stdlib` 下的 145 个 JX 文件，分别用默认选项及 `--fix --migrate` 在临时副本上测试。两组预览与写回结果均和生产版 `jx fmt` 逐字节一致，再次检查均通过。

自举脚本还验证了 1 MiB 输出边界、写入中途失败、陈旧原文、只读文件、特殊权限、软硬链接和可用的扩展属性。写入失败后核对原文件及临时文件清理结果。

## 07-D2 验收范围

调试版和静态 musl 版各处理了 `compiler`、`examples` 与 `src/stdlib` 下的 127 个 JX 文件。默认输出与 Rust 在临时副本上写回的内容逐字节一致，输出再次检查时均无变化。

musl 版还对同一批文件组合使用 `--fix --migrate`。临界值测试包含中文和表情字符，恰好 1 MiB 的结果可再次读取，排版后超过上限两个字节的文件无法另存或写回。

这些结果覆盖仓库样例和测试中的语法。前端仍有[已知范围限制](frontend.md#对照范围与限制)。若工具报告重解析或稳定性错误，会停止写入。
