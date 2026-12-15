"""End-to-end CLI comparison. No npm packages or Python dependencies."""

import argparse
import json
import os
import platform
import shutil
import signal
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
JX = ROOT / "target/x86_64-unknown-linux-musl/release/jx"
EXAMPLES = ROOT / "examples"
# Label, JX input, Node input, independently expected stdout.
CASES = [
    ("hello · 同一份 JS", "hello.js", "hello.js", "你好，世界！\n42\n"),
    ("answer · 类型化函数", "answer.jx", "node/answer.js", "JX 42\n"),
    ("fib(28) · 同一份 JS", "fib.js", "fib.js", "317811\n"),
    ("奇偶判断 · 同一份 JS 循环", "node/tail.js", "node/tail.js", "true\n"),
    ("奇偶判断 · 类型化循环", "loop.jx", "node/tail.js", "true\n"),
    ("奇偶判断 · 尾调用 / 循环", "tail.jx", "node/tail.js", "true\n"),
]


def timed(command, expected):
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
    if result.returncode or result.stderr or result.stdout != expected.encode():
        raise RuntimeError(
            f"{command} exited {result.returncode}: expected {expected!r}, "
            f"got {result.stdout!r}, stderr={result.stderr!r}"
        )
    return ms


def sample(commands, expected, runs, build=None):
    # Round zero verifies every implementation and is not recorded.
    names = list(commands)
    samples = {name: [] for name in names}
    if build:
        samples.update(aot_build=[], aot_total=[])
    for round_no in range(runs + 1):
        for name in names:
            if name == "aot":
                # jx build refuses to overwrite a file. Only remove our own temporary binary.
                commands[name][0].unlink(missing_ok=True)
                compile_ms = timed(build, "")
            elapsed = timed(commands[name], expected)
            if round_no:
                samples[name].append(elapsed)
                if name == "aot":
                    samples["aot_build"].append(compile_ms)
                    samples["aot_total"].append(compile_ms + elapsed)
        if round_no:
            names = names[1:] + names[:1]
    return samples


def benchmark(runs=12):
    if runs < 1:
        raise ValueError("runs must be positive")
    node = shutil.which("node")
    if not node or not JX.is_file():
        raise RuntimeError(f"need node and a musl release build at {JX}")
    cpu_info = Path("/proc/cpuinfo").read_text().splitlines()
    cpu = next((line.split(":", 1)[1].strip() for line in cpu_info
                if line.startswith("model name")), platform.machine())
    report = {
        "jx": subprocess.check_output([JX, "--version"], text=True).strip(),
        "node": subprocess.check_output([node, "--version"], text=True).strip(),
        "rustc": subprocess.check_output(["rustc", "--version"], text=True).strip(),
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
            os.sched_setaffinity(0, {min(affinity)})
            for label, jx_file, node_file, expected in CASES:
                commands = {
                    "vm": [JX, EXAMPLES / jx_file],
                    "node": [node, EXAMPLES / node_file],
                }
                build = None
                if jx_file in ("answer.jx", "loop.jx", "tail.jx"):
                    build = [JX, "build", EXAMPLES / jx_file, "--aot=strict", "-o", native]
                    commands["aot"] = [native]
                samples = sample(commands, expected, runs, build)
                report["cases"].append({
                    "label": label,
                    "jx_file": jx_file,
                    "node_file": node_file,
                    "stdout": expected,
                    "samples_ms": samples,
                    "median_ms": {key: statistics.median(times) for key, times in samples.items()},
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
        f"- 每项先校验 1 次，再轮换顺序采样 {report['runs']} 次，逐次校验输出。表中为新进程从启动到退出的耗时中位数，含 I/O；比值小于 1 表示 VM 用时更短。",
        "- 严格 AOT 每轮重新编译（含 rustc 和链接）并首次运行产物。合计列取每轮两段耗时之和的中位数。`—` 表示该示例不支持严格 AOT。",
        "- `hello` 和 `answer` 主要测启动与输出。VM 和 Node.js 均直接运行源码，没有单独的离线编译步骤。",
        "- `fib(28)` 和 JS 循环各用同一份源码。类型化循环在 JX 中用 i32，Node.js 用 Number；编译器可能优化常量输入，耗时不代表单步开销。",
        "- 奇偶判断的输入均为一百万。只有最后一行比较相互尾调用和循环，不能把该行差异单独归因于引擎。",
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
