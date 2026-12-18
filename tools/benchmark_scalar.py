"""Opt-in scalar backend comparison, separate from the release benchmark."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
from statistics import median
import subprocess
import tempfile

from benchmark import EXAMPLES, JX, sample

CALLS = 32768
SOURCE = EXAMPLES / 'bench/scalar_control.jx'


def reference():
    # Compose x -> 3*x + 1 algebraically rather than copying the benchmark loop.
    scale = 3 ** 32
    bias = (scale - 1) // 2
    state, total = 1, 0
    for _ in range(CALLS):
        state = (scale * state + bias) % 32749
        total += state
    return f'{total}\n'


def check_jit(command, expected, threshold):
    result = subprocess.run([*command, '--jit-stats'], capture_output=True, text=True,
                            timeout=60, check=True)
    stats = result.stderr.strip()
    cold = max(0, threshold - 1)
    prefix = f'jit: compiled=1 calls={CALLS - cold}'
    if threshold:
        prefix += f' cold={cold} declined=0 bytes=[1-9][0-9]*'
    if result.stdout != expected or not re.fullmatch(prefix, stats):
        raise RuntimeError(f'JIT preflight failed: {result.stdout!r}, {stats!r}')
    return stats


def benchmark(runs, threshold):
    if runs < 1 or not 1 <= threshold <= CALLS:
        raise ValueError(f'expected runs >= 1 and 1 <= hot <= {CALLS}')
    node = shutil.which('node')
    cc = shutil.which(os.environ.get('CC', 'cc'))
    if not (node and cc and JX.is_file()):
        raise RuntimeError(f'need Node, CC and a musl release build at {JX}')
    expected = reference()
    affinity = os.sched_getaffinity(0)
    cpu = min(affinity)
    with tempfile.TemporaryDirectory() as tmp:
        outputs = {name: Path(tmp) / name for name in ('elf', 'rust', 'c')}
        commands = {
            'vm': [JX, 'run', SOURCE],
            'jit': [JX, 'run', SOURCE, '--jit'],
            'hot': [JX, 'run', SOURCE, f'--jit-hot={threshold}'],
            **{name: [path] for name, path in outputs.items()},
            'node': [node, EXAMPLES / 'node/scalar_control.js'],
        }
        builds = {
            'elf': [JX, 'build', SOURCE, '--backend=jx', '-o', outputs['elf']],
            'rust': [JX, 'build', SOURCE, '--backend=rust', '-o', outputs['rust']],
            'c': [cc, '-std=c11', '-O2', EXAMPLES / 'c/scalar_control.c', '-o', outputs['c']],
        }
        try:
            os.sched_setaffinity(0, {cpu})
            stats = {mode: check_jit(commands[mode], expected, limit)
                     for mode, limit in [('jit', 0), ('hot', threshold)]}
            # A preflight alone cannot rule out fallback in a later process.
            for mode in stats:
                commands[mode].append('--jit-stats')
            times = sample(commands, expected, runs, builds,
                           stderr_by_name={k: (v + '\n').encode() for k, v in stats.items()})
        finally:
            os.sched_setaffinity(0, affinity)
        return {
            'runs': runs, 'warmups': 1, 'cpu_id': cpu, 'hot_threshold': threshold,
            'jx_sha256': hashlib.sha256(JX.read_bytes()).hexdigest(),
            'versions': {str(tool): subprocess.check_output([tool, '--version'], text=True).splitlines()[0]
                         for tool in [JX, 'rustc', cc, node]},
            'stdout': expected, 'preflight': stats, 'jit_stats_checked_each_run': True,
            'bytes': {name: path.stat().st_size for name, path in outputs.items()},
            'median_ms': {key: median(row) for key, row in times.items()}, 'samples_ms': times,
        }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--runs', type=int, default=5)
    parser.add_argument('--hot', type=int, default=32)
    parser.add_argument('--json', type=Path)
    args = parser.parse_args()
    report = benchmark(args.runs, args.hot)
    if args.json:
        args.json.write_text(json.dumps(report, indent=2) + '\n')
    print('End-to-end process medians (ms); build time separate; C -O2')
    for mode in ['vm', 'jit', 'hot', 'elf', 'rust', 'c', 'node']:
        row = report['median_ms']
        build = f"  build {row[mode + '_build']:.3f}  bytes {report['bytes'][mode]}" if mode in report['bytes'] else ''
        print(f'{mode:>5}  run {row[mode]:.3f}{build}')
    for info in report['preflight'].values():
        print(info)
