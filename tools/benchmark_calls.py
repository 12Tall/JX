"""Compare x86-64 JX calls in two compiler builds using paired ELF runs."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
from statistics import median

from backend_probe import check_elf, run
from benchmark import JX

WARMUP_PAIRS = 4


def cases():
    # The three variants have the same recurrence. The i-th step starts at
    # (7 + 3*floor(i/2) + i%2) mod 101, so period 202 is enough for the oracle.
    def value(i):
        return (7 + 3 * (i // 2) + i % 2) % 101

    def total(n):
        one = [value(i) + value(i + 1) for i in range(202)]
        return sum(one) * (n // 202) + sum(one[:n % 202])

    for name, count, prelude, step in [
        ('leaf', 5000000, '', '1 + i%2'),
        ('call', 2600000, 'fn step(i:i32):i32 {return 1 + i%2}', 'step(i)'),
        ('wide', 1300000, '''fn step(a:i32,b:i32,c:i32,d:i32,e:i32,f:i32,g:i32,h:i32):i32 {
    return a-e+b-h+c-g+d-f+1+a%2
}''', 'step(i,x,sum,n,i,n,sum,x)'),
    ]:
        yield name, prelude + f'''
fn walk(n:i32):i32 {{
    let x=7
    let sum=0
    for i in 0..n {{
        sum+=x
        x+={step}
        if x>=101 {{x-=101}}
        sum+=x
    }}
    return sum
}}
print(walk({count}))
''', total(count)
    # A long hot inner loop and one outer call. Step input and output are
    # both needed; the accumulator and x are live throughout the outer loop.
    blocks = 90000
    yield 'batch', f'''fn next(x:i32):i32 {{
    if x==100 {{return 0}}
    return x+1
}}
fn walk(n:i32):i32 {{
    let x=0
    let sum=0
    for i in 0..n {{
        for j in 0..63 {{
            sum+=x
            x++
            if x==101 {{x=0}}
        }}
        sum+=x
        x=next(x)
    }}
    return sum
}}
print(walk({blocks}))
''', 5050 * (blocks * 64 // 101) + sum(range(blocks * 64 % 101))
    n = 30
    a, b = 0, 1
    for _ in range(n):
        a, b = b, a + b
    yield 'recursive', f'''fn fib(n:i32):i32 {{
    if n<2 {{return n}}
    return fib(n-1)+fib(n-2)
}}
print(fib({n}))
''', a
    n = 3500000
    yield 'tail', f'''fn up(n:i32,x:i32):i32 {{
    if n==0 {{return x}}
    return down(n-1,x+5)
}}
fn down(n:i32,x:i32):i32 {{
    if n==0 {{return x}}
    return up(n-1,x-2)
}}
print(up({n},7))
''', 7 + 3 * (n // 2) + 5 * (n % 2)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def checked_run(command, cwd, expected=b''):
    result, elapsed = run(command, cwd)
    if (result.returncode, result.stdout, result.stderr) != (0, expected, b''):
        raise RuntimeError(f'expected {expected!r} from {command}, got {result!r}')
    return elapsed


def measure(paths, expected, pairs):
    # Always append the two members of a pair at the same list index.
    times = {key: [] for key in paths}
    order = list(paths)
    for i in range(WARMUP_PAIRS + pairs):
        for key in order:
            path = paths[key]
            elapsed = checked_run([path], path.parent, expected)
            if i >= WARMUP_PAIRS:
                times[key].append(elapsed)
        order.reverse()
    return times


def compare(compilers, directory, pairs):
    hashes = {key: digest(path) for key, path in compilers.items()}
    rows = {}
    for name, program, answer in cases():
        source = directory / (name + '.jx')
        source.write_text(program, encoding='utf-8')
        row = rows[name] = dict(source_sha256=digest(source), expected=answer)
        paths = {}
        for key, compiler in compilers.items():
            path = paths[key] = directory / f'{name}-{key}'
            # The source path is embedded in diagnostics. Keep it identical.
            checked_run([compiler, 'build', source.name, '--backend=jx', '-o', path.name], directory)
            if not check_elf(path):
                raise RuntimeError(f'expected a standalone ELF at {path}')
            row[key] = dict(sha256=digest(path), elf_bytes=path.stat().st_size)
        times = measure(paths, f'{answer}\n'.encode(), pairs)
        for key, path in paths.items():
            if digest(path) != row[key]['sha256']:
                raise RuntimeError(f'{path} changed during measurement')
            row[key].update(times_ns=times[key], median_ns=median(times[key]))
        ratios = (b / a for a, b in zip(times['old'], times['new'], strict=True))
        row['paired_pct'] = round(100 * (median(ratios) - 1), 2)
        delta = row['new']['elf_bytes'] - row['old']['elf_bytes']
        print(f"{name}  {delta:+d} bytes  {row['paired_pct']:+.2f}%", flush=True)
    if hashes != {key: digest(path) for key, path in compilers.items()}:
        raise RuntimeError('compiler changed during measurement')
    return dict(sha256=hashes, pairs=pairs, warmup_pairs=WARMUP_PAIRS, cases=rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--baseline', required=True, type=Path)
    parser.add_argument('--jx', type=Path, default=JX)
    parser.add_argument('--out', required=True, type=Path, help='new directory for sources, ELF files and report')
    parser.add_argument('--pairs', type=int, default=64)
    parser.add_argument('--cpu', type=int, default=min(os.sched_getaffinity(0)))
    args = parser.parse_args()
    if args.pairs < 1 or args.cpu not in os.sched_getaffinity(0):
        parser.error('choose a positive pair count and an available CPU')
    compilers = dict(old=args.baseline.resolve(strict=True), new=args.jx.resolve(strict=True))
    directory = args.out.resolve()
    directory.mkdir()
    os.sched_setaffinity(0, {args.cpu})
    report = compare(compilers, directory, args.pairs)
    report.update(cpu=args.cpu, platform=platform.platform(), script_sha256=digest(Path(__file__)))
    with (directory / 'report.json').open('x') as out:
        json.dump(report, out, indent=2)
        out.write('\n')


if __name__ == '__main__':
    main()
