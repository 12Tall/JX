# std.regex 正则表达式

开发版 VM 和 Linux x86-64 默认 `jx build` 内置这个模块，无需安装依赖。运行 `jx run examples/regex.jx` 试用[车票编号示例](../examples/regex.jx)。

```jx
import { compile, find, findAll, replaceAll, test } from "std.regex"

const ticket = compile("([A-Z]+)-([0-9]+)")
const line = "发车🚆 JX-42 和 RX-7"
const first = find(ticket, line)
if first != null {
    print(first.start, first.end, first.text)
    print(first.groups[1], first.groups[2], first.spans[2])
}
print(test(ticket, "JX-9"), findAll(ticket, line).length)
print(replaceAll(ticket, line, "$1#$2"))
```

```text
4 9 JX-42
JX 42 [7, 9]
true 2
发车🚆 JX#42 和 RX#7
```

## 选用入口

除 `compile` 外，首个参数 `p` 可以是模式字符串，也可以是已编译的模式。参数只按位置传入。

与 `std.string` 同时使用时，可通过 `import { find as matchFirst } from "std.regex"` 避开重名。

| 调用 | 结果 | 未命中时 |
| --- | --- | --- |
| `compile(pattern)` | 返回不可变的模式对象。相同的对象可多次使用，搜索位置与捕获结果由每次调用单独保存。 | 编译时不搜索文本 |
| `test(p, text)` | 有匹配时返回 `true` | `false` |
| `find(p, text)` | 返回首个匹配对象 | `null` |
| `findAll(p, text)` | 返回按位置排列的非重叠匹配对象数组 | `[]` |
| `replace(p, text, template)` | 只替换第一个匹配，返回新字符串 | 原文 |
| `replaceAll(p, text, template)` | 替换全部非重叠匹配，返回新字符串 | 原文 |

模式非法、替换引用越界或超过资源上限，都会在调用位置报告错误。模式语法错误还给出解析时的标量位置，从 0 开始。错误不会返回部分结果。

### 读取匹配

`start` 和 `end` 表示左闭右开的 Unicode 标量区间。`text` 等于原文的 `.slice(start, end)`。一个表情标量占一个位置，字母和紧随其后的组合重音占两个位置。

`groups[0]` 是整个匹配，`spans[0]` 为 `[start, end]`。捕获组按左括号出现顺序从 1 编号。未参与的组在两个数组中均为 `null`，参与但匹配空串的组返回 `""` 和等端点区间。

```jx
import { find } from "std.regex"

const m = find("(a)?(😀+)()", "中😀")
print(JSON.stringify(m.groups))
print(JSON.stringify(m.spans))
```

```text
["😀",null,"😀",""]
[[1,2],null,[1,2],[2,2]]
```

### 编写模式

下表使用正则本身的写法。JX 字符串还会解析一层转义，例如匹配连续数字应写 `compile("\\d+")`。

| 写法 | 含义 |
| --- | --- |
| `甲`、`😀`、`\\`、`\.` | 按标量精确匹配。反斜杠可转义 ASCII 标点，也支持 `\n`、`\r`、`\t`。 |
| `.` | 匹配一个标量，排除换行、回车、U+2028 和 U+2029。 |
| `[A-Z0-9]`、`[^，。]` | 字符类与取反类。范围按标量值排列。空类和倒序范围报错。 |
| `\d`、`\w`、`\s` | ASCII 数字、ASCII 字母数字及下划线、Unicode 空白。大写形式分别取反。 |
| `^`、`$` | 整段文本的开始与结束。末尾有换行时，结束位置在换行之后。 |
| `\b`、`\B` | 按 `\w` 判断的单词边界及其反面。 |
| `(ab)`、`(?:ab)`、`a\|b` | 捕获分组、非捕获分组和分支。分支按书写顺序尝试。 |
| `?`、`*`、`+` | 零或一次、任意次、至少一次。重复默认贪婪，加 `?` 改为惰性。 |
| `{n}`、`{m,}`、`{m,n}` | 固定次数、至少 m 次、闭区间内重复。上界不能小于下界。 |

从左到右寻找起点，在同一起点优先选择第一个能使后续模式成功的分支。重复捕获保留该组最后一次成功参与的值。无界循环在同一位置回到同一指令时停止该路径，避免空转。

当前不支持模式内的反向引用、环视、具名组、内联标志或 Unicode 属性表达式。遇到不支持的转义和分组前缀会报错。无需模式语法时可直接使用 `std.string`。

### 替换与零宽匹配

模板中 `$0` 和 `$&` 代表整个匹配，`$1` 等代表对应分组，`$$` 写入一个美元符。连续数字按一个组号解析。未参与的组展开为空串。即使文本未命中，也会先检查模板引用是否合法。

非空匹配后从结束位置继续搜索。空匹配后跳过一个标量再搜索，保留被跳过的原文。末尾的空匹配最多产生一次。

```jx
import { replaceAll } from "std.regex"

print(replaceAll("", "甲😀", "|"))
print(replaceAll("(a)?b", "b ab", "<$1>"))
```

```text
|甲|😀|
<> <a>
```

## 执行范围与资源

文件、`-e` 和 REPL 可用。`--jit` 和 `--jit-hot` 下这些调用仍交给 VM。协程及隔离任务仍遵循各自的导入限制。

在 Linux x86-64 上可直接生成独立 ELF，运行时无需安装 JX。显式指定 `--backend=rust` 仍会在导入时报告 `std.regex requires the VM`。

```sh
jx build examples/regex.jx -o ./regex-demo
./regex-demo
```

默认后端在最后一个引用释放时回收编译好的模式。将单个捕获组或区间保存在外部，不会导致它随原匹配数组一起失效。

实验编译器 [`jxc`](selfhost.md#正则与数值计算) 的 JXB1 和 Linux x86-64 原生 ELF 已支持本模块的全部 6 个函数。

[解析器](../src/stdlib/regex/syntax.rs)先限制模式规模。[匹配器](../src/stdlib/regex/engine.rs)使用有优先级的指令分支和显式路径栈，不按输入长度递归。

相同指令在同一位置的成功条件与已有捕获无关，因此可以用位图去重。全局匹配保留失败分支的记录，只重开下一次搜索共用的端点。固定模式下，搜索工作随输入长度至多线性增长。

| 资源 | 单次操作上限 |
| --- | --- |
| 模式 | 4,096 个标量，32 层分组，16 个捕获组 |
| 编译 | 显式重复计数最多 1,000，展开时最多访问 65,536 个语法节点，生成至多 4,096 条指令 |
| 输入和替换模板 | 输入最多 1,048,576 字节，模板最多 4,096 字节，均按 UTF-8 计 |
| 搜索 | `指令权重之和 × (输入标量数 + 1)` 最多 33,554,432。普通指令权重为 1，字符类按类内条目数计。 |
| 路径 | 最多 1,048,576 个待选分支和捕获边界记录，合计 4 MiB |
| 全局结果 | 最多 4,096 次匹配，含空匹配 |
| 输出 | 所有匹配的捕获文本合计最多 1,048,576 字节，含组 0。替换操作按最终字符串计算同一上限。 |

各上限独立生效。较大的模式可能在输入达到字节上限前就超出搜索预算。调用方保留的多个模式对象和历史结果不共享同一个配额。

## 复验

```sh
cargo test --locked --offline --test cli -- regex::
cargo build --locked --offline
python3 tools/regex_reference.py "${CARGO_TARGET_DIR:-target}/debug/jx"
```

[CLI 用例](../tests/cli/regex.rs)检查特殊字符、空匹配、非法模式、资源上限及长输入。

[独立对照](../tools/regex_reference.py)使用 Python 3.10 以上的标准库和固定种子，默认比较 10,000 组输入。

对照范围限于两边语义一致的模式和字符。零宽后由脚本显式推进一个标量。可匹配空串的重复体另由 JX 用例检查。
