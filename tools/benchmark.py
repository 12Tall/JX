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


def sample(commands, expected, runs):
    # Check every implementation before sampling, then rotate who runs first.
    names = list(commands)
    for name in names:
        timed(commands[name], expected)
    samples = {name: [] for name in names}
    for _ in range(runs):
        for name in names:
            samples[name].append(timed(commands[name], expected))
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
        native = Path(tmp) / "answer"
        report["aot_build_ms"] = timed(
            [JX, "build", EXAMPLES / "answer.jx", "--aot=strict", "-o", native], ""
        )
        affinity = os.sched_getaffinity(0)
        try:
            # All measured programs inherit the same single logical CPU.
            os.sched_setaffinity(0, {min(affinity)})
            for label, jx_file, node_file, expected in CASES:
                commands = {
                    "vm": [JX, EXAMPLES / jx_file],
                    "node": [node, EXAMPLES / node_file],
                }
                if jx_file == "answer.jx":
                    commands["aot"] = [native]
                samples = sample(commands, expected, runs)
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
        "| 示例 | JX VM (ms) | Node.js (ms) | VM / Node 耗时比 | JX AOT 运行 (ms) |",
        "| --- | ---: | ---: | ---: | ---: |",
    ]
    for case in report["cases"]:
        times = case["median_ms"]
        vm, node = times["vm"], times["node"]
        aot = f"{times['aot']:.3f}" if "aot" in times else "—"
        rows.append(f"| {case['label']} | {vm:.3f} | {node:.3f} | {vm / node:.3f}× | {aot} |")
    rows += [
        "",
        f"- 每项先校验 1 次，再轮换顺序采样 {report['runs']} 次，逐次校验输出。表中为新进程从启动到退出的耗时中位数，含 I/O；比值小于 1 表示 VM 用时更短。",
        f"- `answer` 严格 AOT 单次编译另耗 {report['aot_build_ms']:.3f} ms，不计入运行列。`hello` 和 `answer` 主要测启动与输出。",
        "- `fib(28)` 使用相同的递归实现。奇偶判断均执行一百万步，但 JX 用相互尾调用，Node.js 用循环；该行不衡量同一算法的执行速度。",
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
