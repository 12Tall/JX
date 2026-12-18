"""Compare the v0.2.0 and candidate JX builds with C, Rust and Node on Linux x86-64."""
import argparse
import json
import os
from pathlib import Path
import platform
import shutil
from statistics import median
import subprocess
import tempfile

from backend_probe import check_elf
from benchmark import CASES, EXAMPLES, JX, Case, sample
from benchmark_calls import digest
import benchmark_scalar


FLAGS = {'c': ['-std=c11', '-O2'], 'rust': ['--edition=2021', '-C', 'opt-level=2']}


def workloads():
    yield Case('scalar_control', 'bench/scalar_control.jx', benchmark_scalar.reference(),
               ('scalar',), node='node/scalar_control.js', aot=True)
    by_source = {case.source: case for case in CASES}
    for source in ('bench/packets.jx', 'bench/sieve.jx'):
        yield by_source[source]


def peak_rss(command, expected):
    # Keep the program's stderr separate. Never include time(1) in wall samples.
    with tempfile.TemporaryDirectory() as tmp:
        report = Path(tmp) / 'rss'
        result = subprocess.run(['/usr/bin/time', '-f', '%M', '-o', report, '--', *command],
                                stdin=subprocess.DEVNULL, capture_output=True, timeout=60)
        if (result.returncode, result.stdout, result.stderr) != (0, expected.encode(), b''):
            raise RuntimeError(f'RSS check failed for {command}: {result!r}')
        value = report.read_text().strip()
        if not value.isdecimal():
            raise ValueError(f'invalid peak RSS: {value!r}')
        # Linux may not account a short-lived process's resident pages.
        return int(value) or None


def measure_case(case, tools, runs, directory):
    name = Path(case.source).stem
    sources = {'jx': EXAMPLES / case.source, 'node': EXAMPLES / (case.node or case.source),
               'c': EXAMPLES / case.c_file, 'rust': EXAMPLES / 'rust' / f'{name}.rs'}
    hashes = {key: digest(path) for key, path in sources.items()}
    builds = {}
    commands = {}
    for key in ('baseline', 'candidate'):
        elf = key + '_elf'
        builds[elf] = [tools[key], 'build', sources['jx'], '-o', directory / elf]
        commands[elf] = [directory / elf]
        commands[key + '_vm'] = [tools[key], 'run', sources['jx']]
    for key, flags in FLAGS.items():
        builds[key] = [tools[key], *flags, sources[key], '-o', directory / key]
        commands[key] = [directory / key]
    commands['node'] = [tools['node'], sources['node']]

    samples = sample(commands, case.expected, runs, builds)
    medians = {key: median(times) for key, times in samples.items()}
    ratios = {key: medians['candidate_' + key] / medians['baseline_' + key]
              for key in ('elf', 'elf_build', 'elf_total', 'vm')}

    # Measure one additional build and execution per implementation for memory.
    rss, sizes, binaries = {}, {}, {}
    for key, command in commands.items():
        if key in builds:
            output = command[0]
            output.unlink()
            rss[key + '_build'] = peak_rss(builds[key], '')
            if key.endswith('_elf') and not check_elf(output):
                raise RuntimeError(f'expected standalone JX ELF at {output}')
            sizes[key] = output.stat().st_size
            binaries[key] = digest(output)
        rss[key] = peak_rss(command, case.expected)
    if hashes != {key: digest(path) for key, path in sources.items()}:
        raise RuntimeError(f'{name} sources changed during measurement')
    return dict(stdout=case.expected, source_sha256=hashes, samples_ms=samples, median_ms=medians,
                candidate_over_baseline=ratios, peak_rss_kib=rss, bytes=sizes,
                binary_sha256=binaries)


def benchmark(baseline, jx, runs):
    if runs < 1:
        raise ValueError('runs must be positive')
    if platform.system() != 'Linux' or platform.machine() != 'x86_64':
        raise RuntimeError('requires Linux x86-64')
    tools = dict(baseline=baseline.resolve(strict=True), candidate=jx.resolve(strict=True))
    if tools['baseline'].samefile(tools['candidate']):
        raise ValueError('baseline and candidate point to the same file')
    hashes = {key: digest(path) for key, path in tools.items()}
    for key, name in [('c', os.environ.get('CC', 'cc')), ('rust', 'rustc'), ('node', 'node')]:
        tools[key] = shutil.which(name)
        if not tools[key]:
            raise RuntimeError(f'missing {name}')
    versions = {key: subprocess.check_output([tool, '--version'], text=True, timeout=15).splitlines()[0]
                for key, tool in tools.items()}
    if versions['baseline'] != 'jx 0.2.0':
        raise ValueError('expected jx 0.2.0 as baseline')
    affinity = os.sched_getaffinity(0)
    cpu = min(affinity)
    cases = {}
    try:
        os.sched_setaffinity(0, {cpu})
        if os.sched_getaffinity(0) != {cpu}:
            raise RuntimeError('failed to pin the benchmark to one CPU')
        for case in workloads():
            with tempfile.TemporaryDirectory() as tmp:
                cases[Path(case.source).stem] = measure_case(case, tools, runs, Path(tmp))
    finally:
        os.sched_setaffinity(0, affinity)
    if any(digest(tools[key]) != sha for key, sha in hashes.items()):
        raise RuntimeError('JX compiler changed during measurement')
    cpu_name = next((line.split(':', 1)[1].strip() for line in Path('/proc/cpuinfo').read_text().splitlines()
                     if line.startswith('model name')), platform.machine())
    return dict(runs=runs, warmups=1, cpu_id=cpu, cpu=cpu_name, platform=platform.platform(), versions=versions,
                sha256=hashes, flags=FLAGS, cases=cases)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--baseline', required=True, type=Path, help='v0.2.0 musl release binary')
    parser.add_argument('--jx', type=Path, default=JX)
    parser.add_argument('--runs', type=int, default=5)
    parser.add_argument('--out', type=Path, required=True, help='new JSON report')
    args = parser.parse_args()
    if args.out.exists():
        parser.error(f'{args.out} already exists')
    report = benchmark(args.baseline, args.jx, args.runs)
    with args.out.open('x', encoding='utf-8') as output:
        json.dump(report, output, indent=2)
        output.write('\n')
    for name, case in report['cases'].items():
        ratios = case['candidate_over_baseline']
        print(name, 'candidate/baseline', *(f'{key}={ratio:.3f}' for key, ratio in ratios.items()))


if __name__ == '__main__':
    main()
