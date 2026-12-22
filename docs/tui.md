# std.tui 终端界面

可以用 `jx run examples/tui.jx` 打开[模拟电机仪表盘](../examples/tui.jx)，也可以编译成独立程序。

```sh
jx build examples/tui.jx -o dashboard
./dashboard
```

在支持 ANSI 控制序列的交互终端里，用方向键旋转模型，按 `q` 退出。运行 `./dashboard > dashboard.txt` 时，示例只输出一帧普通文本。

开发版 Linux x86-64 在 CPU 上生成字符画，无需图形桌面、GPU、Python 或额外 Rust 包。

## 生成独立的单帧程序

[单帧示例](../examples/tui_snapshot.jx)用 `std.numeric.mean` 计算平均负载，输出 60 列的折线图、三维线框和进度条。程序只写普通文本，适合管道、已接好的串口控制台和日志。

```sh
jx build examples/tui_snapshot.jx -o snapshot
./snapshot
./snapshot > dashboard.txt
```

| 运行方式 | 布局和绘图 | 交互屏幕、键鼠事件 |
| --- | --- | --- |
| `jx run`、REPL | 支持 | 支持，取决于终端能力 |
| Linux x86-64 默认 `jx build` | 支持 | 支持，取决于终端能力 |
| [自举原生版与字节码版](selfhost.md#终端绘图) | 支持 | 支持，取决于终端能力 |
| `jx build --backend=rust` | 导入时拒绝 | 导入时拒绝 |

独立程序可以导入 `panel`、`beside`、`menu`、`gauge`、`chart` 和 `wireframe`。这些函数返回字符串，由调用者决定是否打印。默认 ELF 和自举原生版只在用到交互函数时嵌入终端服务。

## 操作交互仪表盘

| 操作 | 键盘 | 支持 SGR 鼠标的终端 |
| --- | --- | --- |
| 切换焦点 | Tab | 点击面板 |
| 切换折线和柱状图 | b | 宽屏时点击图表 |
| 旋转模型 | 左右改变偏航角，上下改变俯仰角 | 在模型上拖动，或滚动滚轮 |
| 退出 | q、Esc、Ctrl+C 或 Ctrl+D | 使用键盘 |

至少 60 列时并排显示两个视图，较窄时显示当前视图。小于 20 列或 7 行会提示调整窗口。把输出重定向到文件即可保存无控制码的单帧文本。

```sh
jx run examples/tui.jx > dashboard.txt
```

<details>
<summary>查看 80 列终端的首帧</summary>

```text
JX   /   MOTOR 17           13 SAMPLES           LOCAL   /   SIM
+ RPM 3300 / line ====================+ + 3D / housing ------------------------+
|                              *      | |                                      |
|                             * *     | |                                      |
|                             *  *   *| |                                      |
|               *            *   * ** | |              .......o+++++           |
|              * *          *     *   | |      o###....       .  #########o    |
|              *  *        *          | |      +   ####o#########         +    |
|             *    *       *          | |      +       #      .           +    |
|             *     *     *           | |      +       #      .          +     |
|            *       *    *           | |       +      #      .          +     |
|           *        *  **            | |       +      #      .          +     |
|           *         **              | |       +      #   ...o.         +     |
|          *                          | |       +   ....#..     ...     +      |
|      **  *                          | |       o...    #          .... +      |
|     *  **                           | |        ++     #             ##o      |
|     *                               | |          ++   #        #####         |
|    *                                | |            ++ #  ######              |
|  **                                 | |              +o##                    |
|**                                   | |                                      |
+=====================================+ +--------------------------------------+
Load  [################################################-------------------]  72%
q quit   Tab focus   b bars   Arrows rotate   Click / drag / wheel
```

</details>

## 设计与验收计划

先让同一个 JX 仪表盘在本地终端、串口控制台和重定向输出中可读。优先保证键盘可完成全部操作，再为支持鼠标的终端增加点击、拖动和滚轮。

| 阶段 | 实现 | 验收 |
| --- | --- | --- |
| 1 布局 | 纯文本面板、水平拼接、选单、进度条 | 固定宽度、焦点、裁剪、控制字符过滤和小屏降级 |
| 2 绘图 | CPU 折线图、柱状图、可旋转透视线框 | 检查负值、常量、极值、任意顶点与边、旋转和非法输入 |
| 3 终端 | 复用 REPL 的 TTY 支持，按变化区域增量绘制，支持单色 | 伪终端核验备用屏幕、尺寸变化、重复帧和异常退出恢复 |
| 4 输入 | 带超时的事件读取，解析 UTF-8、方向键和 SGR 鼠标 | 分段发送字节，验证键盘、按下、释放、拖动、滚轮和超时 |
| 5 示例 | 在同一仪表盘中切换视图、旋转模型、退出 | 直连 TTY 可操作，重定向只输出单帧纯文本，验证静态 musl 版本 |

### 建议

将布局、图形与终端 I/O 分开，便于先在文件里核对同一帧。串口应用优先减少发出的字节数，按需刷新。

串口沿用已经连接的标准输入和输出。库不猜测设备路径，不打开物理端口，不设置波特率。直接接入串口前须确认对端是交互终端。

## 写一个交互循环

下面的程序用上下键切换选项，按 q、Esc 或 Ctrl+C 退出。在非交互环境中只打印选单。

[布局示例](manual.md#stdtui-终端布局与绘图开发版)展示如何组合图表和面板。

```jx
import { openScreen, closeScreen, drawFrame, readEvent, menu } from "std.tui"

fn choose() {
    const choices = ["Trend", "Mesh"]
    let active = 0
    if !openScreen(false) {
        print(menu(choices, active, 12))
        return active
    }
    defer closeScreen()
    while true {
        drawFrame(menu(choices, active, 12))
        const e = readEvent(1000)
        if e.kind == "eof" { break }
        if e.key == "ctrlC" { break }
        if e.key == "escape" { break }
        if e.key == "q" { break }
        if e.key == "up" { active = 0 }
        if e.key == "down" { active = 1 }
    }
    return active
}

choose()
```

## 文本组件

组件返回普通字符串，调用本身不会打开终端。先用 `print` 检查布局，再切换到交互绘制。多行用换行符分隔，宽高按字符格计算，最大 240 列、100 行。每个文本参数限 128 KiB。

| 函数 | 约定 |
| --- | --- |
| `panel(title, body, w, h, focus)` | 最小 4 × 3，宽高含边框。超出内容裁剪，焦点面板用双线标记 |
| `beside(left, right, gap)` | 按最宽行补空格后拼接，高度不足补空行。总尺寸超限报错 |
| `menu(items, index, w)` | 1 至 100 个字符串，索引从 0 开始，宽度至少 3，当前项用 `>` 标记 |
| `gauge(ratio, w)` | 比例从 0 到 1，宽度至少 8，含百分比 |
| `chart(samples, mode, w, h)` | 1 至 4096 个有限数。模式为 `"line"` 或 `"bar"`，最小 2 × 2 |
| `wireframe(xyz, edges, yaw, pitch, w, h)` | 透视投影，角度单位为弧度，最小 2 × 2。顶点用 `o` 标记，线条字符区分远近 |

折线图按样本范围自动缩放，常量居中。柱状图包含零基线。样本多于列数时多个样本共用一列。只比较同一帧内的形状，跨帧比较时另行标注数值和单位。

三维顶点用一维数组依次存入 x、y、z，最多 1024 点。边按两个从零起算的 `i32` 顶点索引组成，最多 4096 条。模型先居中缩放，再绕 Y 轴和 X 轴旋转。背面的边仍可见。

```jx
import { wireframe } from "std.tui"

const xyz = [-1, -1, 0, 1, -1, 0, 0, 1, 0, 0, 0, 1]
const edges = [0, 1, 1, 2, 2, 0, 0, 3, 1, 3, 2, 3]
print(wireframe(xyz, edges, 0.45, 0.2, 30, 9))
```

排版会过滤终端控制字符。常见中日韩字符按两格计算，复杂组合字符、连字及部分 emoji 可能和终端的实际显示宽度不同。串口对端字符集不明确时建议用 ASCII。

## 终端与事件

| 调用 | 返回和行为 |
| --- | --- |
| `terminalInfo()` | 返回 `interactive`、`cols`、`rows` 和 `color`。无窗口尺寸时采用 80 × 24 |
| `openScreen(mouse)` | 两端都是 TTY 且 `TERM` 未设为 `dumb` 时进入备用屏并返回 true，否则返回 false。重复打开报错 |
| `drawFrame(text)` | 更新变化的行或 ASCII 片段，清掉缩短行的旧内容，返回实际写出的字节数 |
| `drawStyled(text, colors)` | 同上。用每行一个颜色编号控制前景色，缺省为 0。设置非空 `NO_COLOR` 可关闭颜色 |
| `readEvent(ms)` | 同步等待 0 至 60000 毫秒。0 表示立即轮询。返回包含种类、键名、鼠标信息和尺寸的对象 |
| `closeScreen()` | 退出鼠标模式，恢复光标、原屏幕和输入设置。关闭成功返回 true，未打开时返回 false |

颜色编号 0 为默认色。1 至 8 依次为黑、红、绿、黄、蓝、品红、青、白，9 至 16 为相同顺序的粗体色。每帧最多传 100 个编号。不要在帧内容里拼接转义序列。

| `e.kind` | `e.key` 与其他字段 |
| --- | --- |
| `key` | 单个 UTF-8 字符，或 up、down、left、right、home、end、pageUp、pageDown、enter、escape、tab、backTab、backspace、delete、ctrlC、ctrlD |
| `mouse` | down、up、drag、move、wheelUp、wheelDown。`x` 和 `y` 从 1 开始。左、中、右键的 `button` 分别为 0、1、2 |
| `resize` | 重新按 `cols` 和 `rows` 排版，再绘制一帧 |
| `timeout`、`eof`、`unknown` | 分别表示等待到期、输入结束、无法识别的输入。等待到期时可保留当前帧 |

按键和鼠标共用输入流。只有 `openScreen(true)` 才请求 [xterm 鼠标跟踪与 SGR 坐标][xterm]。终端可能忽略请求，应用应保留键盘路径。单独 Esc 等待 80 毫秒，其他不完整序列等待 250 毫秒。

一个交互循环独占标准输入输出，避免同时调用其他读取函数或直接打印。建议在打开成功后立即登记 `defer closeScreen()`。VM、默认 ELF 和两种自举后端在正常退出、未捕获的 JX 错误退出时也会清理。进程被强制终止或因系统资源耗尽而中止时，无法保证恢复。

串口控制台应预先设置好速率、校验和数据位，并把同一个终端接到标准输入和输出。只支持文本的对端可以使用 `TERM=dumb`。管道中可以直接运行独立的单帧程序。

## 复验

```sh
cargo test --locked --offline --bin jx --test cli -- tui::
python3 -B tools/tui_probe.py target/debug/jx --extended
```

[伪终端测试](../tools/tui_probe.py)使用 Python 3.11+，在 VM 和独立 ELF 上分别运行。测试保留 9600 波特率设置，分段注入 UTF-8、方向键、拖动和滚轮，核验尺寸变化、正常退出和运行时错误后的终端设置。

[自举复验](selfhost.md)也会对生成的原生程序和 JXB1 字节码运行同一组事件、仪表盘与重复开关测试。脚本先比对三代编译结果，再为每种运行方式选一份产物连接伪终端。

加上 `--extended` 后，测试还会把 102 帧增量输出还原为完整屏幕，并用独立的组合变换核对 40 组角度和窗口尺寸下的三维顶点位置。

测试还会连续三次打开交互屏幕。前两次显式关闭后核验终端属性，最后一次让程序以退出码 23 自动清理。每轮都验证捕获重复打开错误后仍可继续绘制。

同一组线框会用空 `PATH` 编译成独立 ELF。测试移走源码、清空环境变量后运行程序，逐字节对照 VM 输出。

单色测试首次绘制 `Ready 1` 写出 13 字节，重复绘制为 0，改为 `Ready 2` 写出 7 字节。数字包含光标定位，不含进入和退出屏幕的开销。伪终端没有模拟真实线路的流量、时延或电气特性。

[命令行测试](../tests/cli/tui.rs)对照 VM 和默认 ELF 的输出，覆盖控制字符、中文宽度、错误捕获和移走源码后的执行。交互示例还会在 `--jit-hot` 下运行。

[xterm]: https://invisible-island.net/xterm/ctlseqs/ctlseqs.html
