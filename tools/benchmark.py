"""End-to-end CLI comparison. No npm packages or Python dependencies."""

import argparse
import hashlib
import json
import os
import platform
import shutil
import signal
import statistics
import subprocess
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
JX = ROOT / "target/x86_64-unknown-linux-musl/release/jx"
EXAMPLES = ROOT / "examples"
C_FLAGS = {"c_o2": ["-std=c11", "-O2", "-pthread"],
           "c_o3": ["-std=c11", "-O3", "-pthread"]}


@dataclass(frozen=True)
class Case:
    label: str
    source: str
    expected: str
    features: tuple[str, ...]
    node: str | None = None  # None means both runtimes read the very same file.
    aot: bool = False

    @property
    def c_file(self):
        path = Path(self.source)
        name = path.parent.name if path.name == "main.jx" else path.stem
        if name in ("tail_loop", "loop", "tail"):
            name = "parity"
        return f"c/{name}.c"


# Each implementation must match this contract, not just the other engine.
# The larger cases have independent reference computations in test_benchmark.py.
CASES = [
    Case("hello · 相同源码", "hello.jx", "你好，世界！\n42\n", ("startup", "strings", "ternary")),
    Case("answer · 类型化函数", "answer.jx", "JX 42\n", ("startup", "typed-functions"),
         node="node/answer.js", aot=True),
    Case("fib(28) · 相同源码", "fib.jx", "317811\n", ("recursion",), aot=True),
    Case("奇偶判断 · 相同循环源码", "tail_loop.jx", "true\n", ("while", "bool"), aot=True),
    Case("奇偶判断 · 类型化循环", "loop.jx", "true\n", ("while", "i32"),
         node="tail_loop.jx", aot=True),
    Case("奇偶判断 · 尾调用 / 循环", "tail.jx", "true\n", ("mutual-tail-calls", "ternary"),
         node="tail_loop.jx", aot=True),
    Case("分组处理 · 65,536 个 32 位字", "bench/packets.jx", "48924 224179 -388625355 2137352651\n",
         ("bitwise", "radix-literals", "compound-updates", "do-while", "switch", "fallthrough",
          "continue", "break"), aot=True),
    Case("多语标签 · 8,192 条", "bench/labels.jx", "🏷 東京-43-8 96344 1111 3883 3883 3884 3884\n",
         ("unicode", "templates", "String", "indexOf", "slice", "indexing", "fixed-arrays",
          "array-destructuring"), aot=True),
    Case("测站统计 · 20,000 条", "bench/telemetry.jx", "北站 true 17142 2858 7913.125 true 19998\n",
         ("dynamic-objects", "object-destructuring", "aliases", "identity", "undefined", "f64",
          "division", "defaults")),
    Case("二维滤波 · 24×24×12 轮", "bench/stencil.jx", "651041 117 128 119 0\n",
         ("expression-functions", "bare-conditions", "nested-arrays", "dynamic-arrays", "push",
          "pop", "destructuring-swap", "for"), node="node/stencil.js", aot=True),
    Case("二叉树 · 4,095 个节点", "bench/tree.jx", "2048 245711 123936 true\n",
         ("recursive-struct", "recursion", "object-destructuring", "identity", "aliases",
          "postfix-decrement", "early-return"), node="node/tree.js", aot=True),
    Case("订单结算 · 10,000 单", "bench/orders/main.jx",
         "created 10000 shipped 9231 cancelled 769 line_reads 131122\n"
         "quoted_net_cents 327602044\n"
         "shipped_gross_cents 306130934 discount_cents 3650469 freight_cents 2947689\n"
         "shipped_weight_10g 3461741 payable_cents 305428154 peak_cents 78018 checksum 570175\n",
         ("modules", "diamond-imports", "import-aliases", "live-bindings", "struct", "shorthand",
          "defaults", "object-destructuring", "field-updates", "switch"),
         node="bench/orders/main.mjs", aot=True),
    Case("任务分配模拟 · 16,384 个任务", "bench/schedule.jx",
         "2634 80051602 255465 58926 58931 58930 58922\n",
         ("class", "named-arguments", "defaults", "field-reads", "fixed-arrays", "for"),
         node="node/schedule.js", aot=True),
    Case("配送路线 · 512 条 × 8 站", "bench/routes.jx", "1238974 2709 9231 243225\n",
         ("for-in", "half-open-range", "iteration-index", "unicode", "loop-destructuring",
          "parameter-destructuring", "class", "dynamic-arrays", "defaults", "continue"),
         node="node/routes.js", aot=True),
    Case("调用点推断 · 8,192 轮", "bench/inference.jx", "1025697 52430 869275 job-hot\n",
         ("call-site-inference", "unannotated-parameters", "unannotated-returns",
          "i32", "string", "bool", "recursion"), aot=True),
    Case("库存流水 · 8 个货位 × 2,048 轮", "bench/inventory.jx", "94198 12290 1130357 12 821460\n",
         ("instance-methods", "implicit-fields", "this", "method-chaining", "named-arguments",
          "class", "dynamic-arrays", "for-in", "call-site-inference"),
         node="node/inventory.js", aot=True),
    Case("阶梯电价 · 65,536 条 × 3 套费率", "bench/tariffs.jx",
         "344073987 393192252 365906917 15711 615653\n",
         ("class", "single-inheritance", "override", "super", "inherited-constructor-parameters",
          "explicit-constructor-forwarding", "this", "i32"), node="node/tariffs.js", aot=True),
    Case("仪表采样 · 65,536 轮 × 2 次", "bench/meters.jx",
         "258 2053568 6160061 568557 266988\n",
         ("interface", "runtime-dispatch", "interface-arrays", "interface-parameters",
          "concrete-calls", "field-updates", "i32"), node="node/meters.js", aot=True),
    Case("装配线模拟 · 4 条线 × 4,096 次", "bench/assembly.jx",
         "24589 6 1\n24562 8 21\n25831 4 16\n26720 4 9\n29367 596060\n",
         ("class", "automatic-composition", "component-initializers", "component-aliases",
          "method-conflict-resolution", "method-forwarding", "independent-instances", "i32"),
         node="node/assembly.js", aot=True),
    Case("配送车队 · 6 辆车共 20,480 趟", "bench/fleet.jx",
         "164361 85248\n161070 82024\n163280 85322\n159874 81860\n163687 85430\n160536 81876\n"
         "26034565 141 570189\n",
         ("class", "single-inheritance", "override", "super", "interface-arrays",
          "runtime-dispatch", "automatic-composition", "method-conflict-resolution",
          "field-updates", "aliases", "named-arguments", "defaults", "half-open-range",
          "for-in", "allocation-in-loop", "i32"), node="node/fleet.js", aot=True),
    Case("ASCII 测站报头 · 8,192 条", "bench/ascii.jx",
         "x-flow:G 7710 482 -504 504 1288677 1288770 119934\n",
         ("std.math", "std.ascii", "ascii-validation", "case-normalization", "range-aggregation"),
         node="node/ascii.js", aot=True),
    Case("按槽转账 · 32,768 笔", "bench/loans.jx", "100008 99999 100003 800000 376989\n",
         ("scoped-borrows", "raw", "element-loans", "dynamic-overlap-guard", "aliases", "i32"),
         node="node/loans.js", aot=True),
    Case("加权采样 · 16,384 笔", "bench/readings.jx", "5462 1092268 10922 2184313 850741\n",
         ("borrow-parameters", "returned-borrows", "field-loans", "fixed-arrays", "named-structs"),
         node="node/readings.js", aot=True),
    Case("跨模块发货 · 16,384 笔", "bench/dispatch/main.jx", "27378 41101 0 0 0 3521 725134\n",
         ("module-borrows", "import-aliases", "nominal-fields", "fixed-arrays", "i32"),
         node="bench/dispatch/main.mjs", aot=True),
    Case("双区轮换 · 8,192 轮", "bench/ranges.jx", "23302 22018 26114 39585 785953\n",
         ("range-loans", "relative-index", "dynamic-overlap-guard", "fixed-arrays", "i32"),
         node="node/ranges.js", aot=True),
    Case("槽位归还 · 16,384 批", "bench/cleanup.jx", "3 3 5 7 618574\n",
         ("defer", "early-return", "lifo", "dynamic-arrays", "i32"),
         node="node/cleanup.js", aot=True),
    Case("缓冲区交接 · 8,192 批", "bench/resources.jx", "8192 362190\n",
         ("std.resource", "shared-readers", "exclusive-writer", "deferred-close", "defer"),
         node="node/resources.js", aot=True),
    Case("所有权接力 · 16,384 次", "bench/ownership.jx", "16384 511762 512049 511834 511870 610236\n",
         ("std.resource", "ownership-transfer", "busy-retry", "stale-cleanup", "i32"),
         node="node/ownership.js", aot=True),
    Case("单槽投递 · 8,192 批", "bench/handoff.jx", "13653 2731 8192 955953\n",
         ("std.task", "bounded-slot", "ticket-cancel", "retry", "ownership-transfer"),
         node="node/handoff.js", aot=True),
    Case("后台前缀和 · 4 × 8,192 项", "bench/workers.jx", "65484 232422\n",
         ("std.task", "parallel-all", "native-worker", "checked-scan", "ownership-transfer"),
         node="node/workers.js", aot=True),
    Case("并行标量变换 · 4 × 8,192 项", "bench/parallel.jx", "697384297 431427\n",
         ("std.task", "parallel", "start-map", "isolated-functions", "checked-arithmetic"),
         node="node/parallel.js", aot=True),
    Case("限时等待 · 2 × 8,192 项", "bench/deadline.jx", "503656405 58349\n",
         ("std.task", "group-deadline", "timed-join", "checked-scan", "start-map"),
         node="node/deadline.js", aot=True),
    Case("双路标定 · 2 × 8,192 项", "bench/kernels.jx", "1022 5263 10637138 298729\n",
         ("std.task", "start-map", "closed-calls", "scalar-locals", "early-return"),
         node="node/kernels.js", aot=True),
    Case("四路依赖 · 4 × 4,096 项", "bench/waits.jx", "90205192 218561\n",
         ("std.task", "plan-map", "wait-all", "wait-either", "dependency-check"),
         node="node/waits.js", aot=True),
    Case("两阶段交接 · 4 × 4,096 项", "bench/audit.jx", "725617 749773\n",
         ("std.resource", "std.task", "plan-map", "wait-either", "timed-join", "checked-scan"),
         node="node/audit.js", aot=True),
    Case("堆排序 · 8,192 个重复键", "bench/heapsort.jx", "0 1023 2046 3113\n",
         ("heapsort", "sift-down", "array-mutation"), node="node/heapsort.js", aot=True),
    Case("广度优先搜索 · 16,384 个顶点", "bench/bfs.jx", "16384 12 141936 449789\n",
         ("bfs", "queue", "indirect-indexing"), node="node/bfs.js", aot=True),
    Case("0/1 背包 · 128 件 × 容量 1,024", "bench/knapsack.jx", "1620 4465 6384 161683\n",
         ("dynamic-programming", "reverse-traversal"), node="node/knapsack.js", aot=True),
    Case("整数矩阵乘法 · 48×48", "bench/matmul.jx", "4852095 233566378 755894\n",
         ("matrix-product", "strided-access", "i32"), node="node/matmul.js", aot=True),
    Case("二分下界 · 16,384 次查询", "bench/bisect.jx", "2048 67129344 801568\n",
         ("binary-search", "duplicate-keys", "bounds"), node="node/bisect.js", aot=True),
    Case("位图素数筛 · 65,536 以内", "bench/sieve.jx", "6542 202288087 626121\n",
         ("sieve", "packed-bitset", "bitwise"), node="node/sieve.js", aot=True),
]


def timed(command, expected, *, expected_stderr=b""):
    # Popen.wait(timeout=...) can add milliseconds of polling to short runs.
    # On Linux, keep a deadline without polling the child during measurement.
    def expired(signum, frame):
        raise TimeoutError(f"{command} exceeded 60 seconds")

    previous = signal.signal(signal.SIGALRM, expired)
    signal.alarm(60)
    try:
        start = time.perf_counter_ns()
        result = subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True)
        ms = (time.perf_counter_ns() - start) / 1_000_000
    finally:
        signal.alarm(0)
        signal.signal(signal.SIGALRM, previous)
    if result.returncode or result.stderr != expected_stderr or result.stdout != expected.encode():
        raise RuntimeError(
            f"{command} exited {result.returncode}: expected {expected!r}, "
            f"got {result.stdout!r}, stderr={result.stderr!r}"
        )
    return ms


def sample(commands, expected, runs, builds, *, stderr_by_name=None):
    # Round zero verifies every implementation and is not recorded.
    names = list(commands)
    samples = {name: [] for name in names}
    for name in builds:
        samples[f"{name}_build"] = []
        samples[f"{name}_total"] = []
    for round_no in range(runs + 1):
        for name in names:
            if name in builds:
                # Only remove the private temporary output of this compiler.
                commands[name][0].unlink(missing_ok=True)
                compile_ms = timed(builds[name], "")
            if stderr_by_name and name in stderr_by_name:
                elapsed = timed(commands[name], expected, expected_stderr=stderr_by_name[name])
            else:
                elapsed = timed(commands[name], expected)
            if round_no:
                samples[name].append(elapsed)
                if name in builds:
                    samples[f"{name}_build"].append(compile_ms)
                    samples[f"{name}_total"].append(compile_ms + elapsed)
        if round_no:
            names = names[1:] + names[:1]
    return samples


def benchmark(runs=12):
    if runs < 1:
        raise ValueError("runs must be positive")
    node = shutil.which("node")
    if not node or not JX.is_file():
        raise RuntimeError(f"need node and a musl release build at {JX}")
    cc = shutil.which(os.environ.get("CC", "cc"))
    if not cc:
        raise RuntimeError("need a C11 compiler with pthread support (set CC to its executable)")
    cpu_info = Path("/proc/cpuinfo").read_text().splitlines()
    cpu = next((line.split(":", 1)[1].strip() for line in cpu_info
                if line.startswith("model name")), platform.machine())
    report = {
        "jx": subprocess.check_output([JX, "--version"], text=True).strip(),
        "jx_sha256": hashlib.sha256(JX.read_bytes()).hexdigest(),
        "node": subprocess.check_output([node, "--version"], text=True).strip(),
        "rustc": subprocess.check_output(["rustc", "--version"], text=True).strip(),
        "cc": subprocess.check_output([cc, "--version"], text=True).splitlines()[0],
        "cc_path": cc,
        "c_flags": C_FLAGS,
        "system": f"{platform.system()} {platform.release()} {platform.machine()}",
        "cpu": cpu,
        "logical_cpus_per_run": 1,
        "runs": runs,
        "warmups": 1,
        "cases": [],
    }
    with tempfile.TemporaryDirectory() as tmp:
        native = Path(tmp) / "native"
        affinity = os.sched_getaffinity(0)
        try:
            # All measured programs inherit the same single logical CPU.
            report["cpus"] = [min(affinity)]
            os.sched_setaffinity(0, report["cpus"])
            for case in CASES:
                node_file = case.node or case.source
                commands = {
                    "vm": [JX, EXAMPLES / case.source],
                    "node": [node, EXAMPLES / node_file],
                }
                builds = {}
                if case.aot:
                    builds["aot"] = [JX, "build", EXAMPLES / case.source, "--aot=strict", "-o", native]
                    commands["aot"] = [native]
                for name, flags in C_FLAGS.items():
                    output = Path(tmp) / name
                    builds[name] = [cc, *flags, EXAMPLES / case.c_file, "-o", output]
                    commands[name] = [output]
                samples = sample(commands, case.expected, runs, builds)
                medians = {key: statistics.median(times) for key, times in samples.items()}
                report["cases"].append({
                    "label": case.label,
                    "jx_file": case.source,
                    "node_file": node_file,
                    "c_file": case.c_file,
                    "same_source": case.node is None,
                    "features": list(case.features),
                    "stdout": case.expected,
                    "samples_ms": samples,
                    "median_ms": medians,
                    "aot_over_c": {k: medians["aot"] / medians[k] for k in C_FLAGS} if case.aot else {},
                })
        finally:
            os.sched_setaffinity(0, affinity)
    return report


def markdown(report):
    rows = [
        "## 示例性能对比",
        "",
        f"{report['jx']}（musl release） · Node.js {report['node']} · {report['rustc']}",
        "",
        f"{report['system']} · {report['cpu']} · 绑定同一逻辑核",
        "",
        "| 示例 | JX VM (ms) | Node.js (ms) | VM / Node | AOT 编译 (ms) | AOT 运行 (ms) | AOT 编译 + 首次运行 (ms) |",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for case in report["cases"]:
        times = case["median_ms"]
        vm, node = times["vm"], times["node"]
        aot = " | ".join(f"{times[k]:.3f}" if k in times else "—"
                         for k in ("aot_build", "aot", "aot_total"))
        rows.append(f"| {case['label']} | {vm:.3f} | {node:.3f} | {vm / node:.3f}× | {aot} |")
    rows += [
        "",
        "### C 原生对照",
        "",
        f"{report['cc']} · {' / '.join(' '.join(flags) for flags in report['c_flags'].values())}",
        "",
        "| 用例 | AOT 运行 | C -O2 编译 | 运行 | 合计 | AOT / -O2 | C -O3 编译 | 运行 | 合计 | AOT / -O3 |",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for case in report["cases"]:
        times = case["median_ms"]
        cells = [case["label"], f"{times['aot']:.3f}" if "aot" in times else "—"]
        for name in C_FLAGS:
            cells.extend(f"{times[name + suffix]:.3f}" for suffix in ("_build", "", "_total"))
            ratio = case["aot_over_c"].get(name)
            cells.append(f"{ratio:.3f}×" if ratio is not None else "—")
        rows.append("| " + " | ".join(cells) + " |")
    rows += [
        "",
        "- C 表单位为毫秒。AOT / C 只比较运行时间的中位数，小于 1 表示 AOT 更快。两档 C 每轮均重新编译、链接并首次运行。",
        "- C 使用系统编译器默认链接方式，JX 为静态 musl；C 用 pthread 实现后台计算，不模拟完整的 JX 借用、取消与调度机制。单核结果不代表多核加速比。",
        f"- 每项先校验 1 次，再轮换顺序采样 {report['runs']} 次，逐次校验输出。表中为新进程从启动到退出的耗时中位数，含 I/O；VM / Node 小于 1 表示 VM 用时更短。",
        "- 严格 AOT 每轮重新编译（含 rustc 和链接）并首次运行产物。合计列取每轮两段耗时之和的中位数。`—` 表示该示例不计严格 AOT。",
        "- `hello` 和 `answer` 主要测启动与输出。VM 和 Node.js 均直接运行源码，没有单独的离线编译步骤。",
        "- `hello`、`fib(28)`、未标注循环、分组处理、多语标签、测站统计和调用点推断由 JX 和 Node.js 共用源码，C 单独实现。标签只对基本多文种平面内的文本取索引，避免 UTF-16 与 Unicode 标量位置不同。",
        "- 奇偶判断的输入均为一百万；Node.js 和 C 使用等价循环。二维滤波、二叉树与订单结算使用相同输入和算法；订单的模块组织和对象表示不同。",
        "- 库存流水用同样的补货、出库和计价规则，JX 使用命名方法实参，Node.js 使用选项对象。",
        "- 阶梯电价对每条用量分别计算三套账单，JX 与 Node.js 使用相同的三档电价、峰时加价和谷时抵扣规则。",
        "- 配送车队使用相同的派车、行程成本与里程巡检规则；JX 通过接口派发并自动转发货物台账方法，Node.js 显式转发。",
        "- ASCII 测站报头先剔除非 ASCII 记录，再统一字段名和通道的大小写，并按通道奇偶汇总读数跨度。JX 使用标准库，Node.js 使用相应的内置操作。",
        "- JX 整数用 i32，Node.js 用 Number。编译器可能优化常量输入，耗时不代表单步开销，不能把不同实现的差异单独归因于引擎。",
        "- 结果只适用于本次环境，不代表常驻进程的稳态吞吐量。",
    ]
    return "\n".join(rows) + "\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runs", type=int, default=12)
    parser.add_argument("--json", type=Path, help="save metadata and raw samples")
    args = parser.parse_args()
    result = benchmark(args.runs)
    if args.json:
        args.json.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n")
    print(markdown(result), end="")
