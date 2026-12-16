"""Linux mixed-range comparison. Use taskset to select the inherited CPU mask."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import statistics
import subprocess
import tempfile

from benchmark import C_FLAGS, EXAMPLES, JX, sample, timed

SOURCE = EXAMPLES / 'bench/partitions.jx'
C_SOURCE = EXAMPLES / 'c/partitions.c'
DEFAULT_SIZE = 262144
VARIANTS = {f'{opt}_{mode}{suffix}': [*flags, f'-DSTAGED={staged}', f'-DREUSE={reuse}']
            for opt, flags in C_FLAGS.items()
            for reuse, suffix in enumerate(('', '_reuse'))
            for staged, mode in enumerate(('direct', 'staged'))}


def expected(n=DEFAULT_SIZE):
    # Each quarter is a uniform offset plus two sparse endpoints. The
    # endpoints sum to ten in every quarter, independent of the offset.
    lines = []
    for batch in range(16):
        dst = 2 * (batch % 2)
        src = 2 - dst
        writes = batch // 2 + 1
        reads = (batch + 1) // 2
        values = [7 + dst + writes * 3, 3 - (dst + 1) - writes * 2]
        for index, delta in [(src, 3), (src + 1, -2)]:
            values.extend([7 + index + reads * delta * (n // 2), 10 + reads * delta * n])
        lines.append(' '.join(map(str, values)))
    return '\n'.join(lines) + '\n'


def variants(c_native, c_avx2=False):
    if c_native and c_avx2:
        raise ValueError('choose one C comparison per report')
    if not c_native and not c_avx2:
        return VARIANTS
    extra = '-march=native' if c_native else '-DJX_AVX2=1'
    return {name: [*flags, extra] for name, flags in VARIANTS.items()}


def sized_source(directory, size):
    # Both language implementations use a compile-time size. Never modify
    # the checked-in example or reuse generated files between measurements.
    if size == DEFAULT_SIZE:
        return SOURCE
    text = SOURCE.read_text()
    marker = f'const n = {DEFAULT_SIZE}\n'
    if text.count(marker) != 1:
        raise ValueError('expected one partition size declaration')
    source = directory / SOURCE.name
    source.write_text(text.replace(marker, f'const n = {size}\n'))
    return source


def benchmark(runs, *, c_native=False, c_avx2=False, size=DEFAULT_SIZE):
    if runs < 1:
        raise ValueError('runs must be positive')
    if not 2 <= size <= DEFAULT_SIZE:
        raise ValueError(f'partition size must be in 2..{DEFAULT_SIZE}')
    if c_avx2 and size % 256:
        raise ValueError('AVX2 C requires whole 256-element blocks')
    cc = shutil.which(os.environ.get('CC', 'cc'))
    if not cc or not JX.is_file():
        raise RuntimeError(f'need CC with pthread support and a musl release build at {JX}')
    output = expected(size)
    configs = variants(c_native, c_avx2)
    if size != DEFAULT_SIZE:
        configs = {k: [*v, f'-DRANGE_SIZE={size}'] for k, v in configs.items()}
    with tempfile.TemporaryDirectory() as tmp:
        source = sized_source(Path(tmp), size)
        timed([JX, 'run', source, '--check-safety'], output)  # correctness only
        binary = Path(tmp) / 'aot'
        commands = {'aot': [binary]}
        builds = {'aot': [JX, 'build', source, '--aot=strict', '-o', binary]}
        for name, flags in configs.items():
            binary = Path(tmp) / name
            commands[name] = [binary]
            builds[name] = [cc, *flags, C_SOURCE, '-o', binary]
        samples = sample(commands, output, runs, builds)
    medians = {k: statistics.median(v) for k, v in samples.items()}
    return {
        'runs': runs, 'warmups': 1, 'cpus': sorted(os.sched_getaffinity(0)),
        'range_size': size, 'ranges': 4, 'batches': 16,
        'c_isa': 'avx2' if c_avx2 else 'native' if c_native else 'default',
        'system': platform.platform(),
        'cpu': next((line.split(':', 1)[1].strip() for line in Path('/proc/cpuinfo').read_text().splitlines()
                     if line.startswith('model name')), platform.machine()),
        'jx_sha256': hashlib.sha256(JX.read_bytes()).hexdigest(),
        'rustc': subprocess.check_output(['rustc', '--version'], text=True).strip(),
        'cc': subprocess.check_output([cc, '--version'], text=True).splitlines()[0],
        'flags': configs, 'stdout': output, 'samples_ms': samples, 'median_ms': medians,
        'aot_over_c': {name: medians['aot'] / medians[name] for name in configs},
        'staged_minus_direct_ms': {
            opt + suffix: medians[opt + '_staged' + suffix] - medians[opt + '_direct' + suffix]
            for opt in C_FLAGS for suffix in ('', '_reuse')
        },
    }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--runs', type=int, default=18)
    parser.add_argument('--json', type=Path, required=True)
    parser.add_argument('--size', type=int, default=DEFAULT_SIZE, help='elements per range')
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--c-native', action='store_true',
                      help='add -march=native to C builds only; JX uses runtime CPU detection')
    mode.add_argument('--c-avx2', action='store_true',
                      help='use hand-written checked AVX2 C kernels (requires AVX2)')
    args = parser.parse_args()
    report = benchmark(args.runs, c_native=args.c_native, c_avx2=args.c_avx2, size=args.size)
    args.json.write_text(json.dumps(report, indent=2) + '\n')
    print('CPU IDs:', report['cpus'], 'elements per range:', report['range_size'])
    print('C ISA:', 'hand-written AVX2' if args.c_avx2 else
          '-march=native' if args.c_native else 'compiler default')
    print('median ms                 build       run     total')
    for name in ['aot', *VARIANTS]:
        times = [report['median_ms'][name + suffix] for suffix in ('_build', '', '_total')]
        print(f'{name:21}', ''.join(f'{v:10.3f}' for v in times))
