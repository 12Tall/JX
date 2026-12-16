"""Measure mixed-range workloads on one CPU and on the runner's available CPUs."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

import benchmark_partitions as partitions

# Below the SIMD threshold, across a quantum with a scalar tail, at the
# lane-expansion threshold, and at the maximum four-way buffer size.
SIZES = (31, 4097, 65536, partitions.DEFAULT_SIZE)


def avx2_available():
    # Probe the actual C kernel, not a guessed runner CPU model. Only the
    # oracle's explicit unsupported-CPU code is a skip; failures are fatal.
    with tempfile.TemporaryDirectory() as tmp:
        exe = Path(tmp) / 'probe'
        subprocess.run([os.environ.get('CC', 'cc'), '-std=c11', '-O3',
                        Path(__file__).with_name('test_partitions_avx2.c'), '-o', exe],
                       check=True, timeout=60)
        result = subprocess.run([exe], timeout=10)
        if result.returncode == 77:
            return False
        result.check_returncode()
        return True


def benchmark(runs):
    if runs < 1:
        raise ValueError('runs must be positive')
    available = os.sched_getaffinity(0)
    masks = [{min(available)}]
    profiles = [(size, 'default') for size in SIZES]
    profiles.append((partitions.DEFAULT_SIZE, 'native'))
    skipped = []
    if len(available) > 1:
        masks.append(available)
    else:
        skipped.append('仅有一个可用逻辑核，跳过多核组。')
    if avx2_available():
        profiles.append((partitions.DEFAULT_SIZE, 'avx2'))
    else:
        skipped.append('CPU 不支持 AVX2，跳过手写 AVX2 C 对照。')
    results = []
    try:
        for mask in masks:
            os.sched_setaffinity(0, mask)
            if os.sched_getaffinity(0) != mask:
                raise RuntimeError('CPU affinity changed during benchmark')
            for size, isa in profiles:
                print(f'CPUs={sorted(mask)} size={size} C={isa}', file=sys.stderr, flush=True)
                results.append(partitions.benchmark(runs, size=size, c_native=isa == 'native',
                                                    c_avx2=isa == 'avx2'))
    finally:
        os.sched_setaffinity(0, available)
    return {'available_cpus': sorted(available), 'runs': runs, 'skipped': skipped, 'cases': results}


def markdown(report):
    rows = [
        '## 区间并行专项', '',
        f"每组 4 个区间 × 16 批，预热一次，逐轮重新编译并首次运行 {report['runs']} 次。",
        '单位为毫秒，均为独立中位数。比值只用运行时间，C 为 -O3 暂存复用。', '',
        '| 逻辑核 | 每区间项数 | C 指令集 | AOT 编译 | 运行 | 合计 | C 编译 | 运行 | 合计 | AOT / C |',
        '|---:|---:|---|---:|---:|---:|---:|---:|---:|---:|',
    ]
    for case in report['cases']:
        c = 'c_o3_staged_reuse'
        cells = [str(len(case['cpus'])), str(case['range_size']), case['c_isa']]
        cells.extend(f"{case['median_ms'][name + suffix]:.3f}" for name in ('aot', c)
                     for suffix in ('_build', '', '_total'))
        cells.append(f"{case['aot_over_c'][c]:.3f}×")
        rows.append('| ' + ' | '.join(cells) + ' |')
    rows += ['', '完整 8 组 C 配置、CPU 编号和逐轮样本见 `partitions.json`。']
    rows.extend(f'- {reason}' for reason in report['skipped'])
    return '\n'.join(rows) + '\n'


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--runs', type=int, default=9)
    parser.add_argument('--json', type=Path, required=True)
    args = parser.parse_args()
    report = benchmark(args.runs)
    args.json.write_text(json.dumps(report, indent=2, ensure_ascii=False) + '\n')
    print(markdown(report), end='')
