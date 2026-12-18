"""Compare three Linux JX VMs on the packed sieve and its loop controls."""
import argparse
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import tempfile

from benchmark import CASES, EXAMPLES, JX, sample
from benchmark_calls import digest


def replace_once(source, before, after):
    if source.count(before) != 1:
        raise ValueError(f'unexpected sieve source: expected one {before!r}')
    return source.replace(before, after)


def workloads():
    case = next(case for case in CASES if case.source == 'bench/sieve.jx')
    source = (EXAMPLES / case.source).read_text(encoding='utf-8')
    # Keep the loop bodies for parsing and bytecode compilation, but run none.
    startup = replace_once(source, 'const n = 65536', 'const n = 2')
    startup = replace_once(startup, '0..2048', '0..0')
    yield 'startup', startup, '0 0 0\n'

    # Sample first, middle and last signed words before the count pass.
    mark = replace_once(source, 'for p in 2..n', 'for p in 2..2')
    mark = replace_once(mark, 'print(count, sum, digest)', 'print(bits[0], bits[1024], bits[2047])')
    yield 'mark', mark, '1601558352 -539002889 -163841\n'

    # With an all-zero bitmap the accumulator runs 65,534 times instead of
    # 6,542. Both controls include initialization; their times are not additive.
    scan = replace_once(source, 'p * p < n', 'p * p < 2')
    yield 'scan', scan, '65534 2147450879 232875\n'
    yield 'full', source, case.expected


def probe(baseline, before, jx, runs):
    if runs < 1:
        raise ValueError('runs must be positive')
    tools = dict(baseline=baseline.resolve(strict=True), before=before.resolve(strict=True),
                 candidate=jx.resolve(strict=True))
    if len(set(tools.values())) != len(tools):
        raise ValueError('provide three separate VM paths')
    hashes = {key: digest(path) for key, path in tools.items()}
    versions = {key: subprocess.check_output([path, '--version'], text=True, timeout=15).strip()
                for key, path in tools.items()}
    affinity = os.sched_getaffinity(0)
    cpu = min(affinity)
    cases = {}
    try:
        os.sched_setaffinity(0, {cpu})
        if os.sched_getaffinity(0) != {cpu}:
            raise RuntimeError('failed to pin the VM probe to one CPU')
        with tempfile.TemporaryDirectory() as tmp:
            script = Path(tmp) / 'sieve.jx'
            commands = {key: [path, 'run', script] for key, path in tools.items()}
            for name, source, expected in workloads():
                script.write_text(source, encoding='utf-8')
                times = sample(commands, expected, runs, {})
                cases[name] = dict(source_sha256=digest(script), stdout=expected, samples_ms=times,
                                   median_ms={k: median(v) for k, v in times.items()})
    finally:
        os.sched_setaffinity(0, affinity)
    if hashes != {key: digest(path) for key, path in tools.items()}:
        raise RuntimeError('VM changed during measurement')
    return dict(cpu_id=cpu, runs=runs, warmups=1, sha256=hashes, versions=versions, cases=cases)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--baseline', type=Path, required=True, help='v0.2.0 binary')
    parser.add_argument('--before', type=Path, required=True, help='binary before the VM change')
    parser.add_argument('--jx', type=Path, default=JX)
    parser.add_argument('--runs', type=int, default=12)
    parser.add_argument('--out', type=Path, required=True, help='new JSON report')
    args = parser.parse_args()
    if args.out.exists():
        parser.error(f'{args.out} already exists')
    report = probe(args.baseline, args.before, args.jx, args.runs)
    with args.out.open('x', encoding='utf-8') as output:
        json.dump(report, output, indent=2)
        output.write('\n')
    for name, row in report['cases'].items():
        print(name, *(f'{k}={v:.3f}ms' for k, v in row['median_ms'].items()))


if __name__ == '__main__':
    main()
