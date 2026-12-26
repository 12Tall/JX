"""Build a JX shared library, or load one and call it through ctypes.

The Windows workflow builds the .dll on Linux and runs `check` on Windows.
"""
import argparse
import ctypes
from pathlib import Path
import subprocess
import sys
import tempfile

SOURCE = """let calls: i32 = 0
print("start")
export fn add(a: i32, b: i32): i32 { calls += 1; return a + b }
export fn count(): i32 => calls
export fn mix(n: u64, x: f64, up: bool, d: i64): f64 => up ? f64(n % u64(10)) + x : x - f64(d)
"""


def build(jx, output):
    windows = output.suffix == '.dll'
    with tempfile.TemporaryDirectory() as tmp:
        (Path(tmp) / 'main.jx').write_text(SOURCE)
        subprocess.run([jx, 'build', 'main.jx', '--emit=shared', '-o', output,
                        '--target=x86_64-' + ('windows' if windows else 'linux')],
                       cwd=tmp, check=True)


def call(path):
    library = ctypes.CDLL(str(path))
    library.jx_mix.argtypes = (ctypes.c_uint64, ctypes.c_double, ctypes.c_bool, ctypes.c_int64)
    library.jx_mix.restype = ctypes.c_double
    assert library.jx_add(20, 22) == 42 and library.jx_add(-3, 1) == -2
    assert library.jx_count() == 2
    assert library.jx_mix(2**64 - 1, 0.5, True, 0) == 5.5
    assert library.jx_mix(0, 0.5, False, -2**40) == 2**40 + 0.5
    for name in ('jxrt_init', 'main'):
        assert not hasattr(library, name), name
    library.jx_add(2**31 - 1, 1)
    sys.exit('the overflow did not end the process')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('build', 'check', 'call'))
    parser.add_argument('library', type=Path)
    parser.add_argument('--jx', type=Path)
    args = parser.parse_args()
    path = args.library.resolve()
    if args.mode == 'build':
        return build(args.jx.resolve(strict=True), path)
    if args.mode == 'call':
        return call(path)
    # An uncaught JX error ends the host, so call from a second process.
    result = subprocess.run([sys.executable, '-B', __file__, 'call', path],
                            capture_output=True, text=True, encoding='utf-8', timeout=60)
    observed = (result.returncode, result.stdout, result.stderr)
    if observed != (1, 'start\n', 'main.jx:3:59: i32 overflow\n'):
        sys.exit(f'unexpected result: {observed!r}')
    print('loaded', path.name)


if __name__ == '__main__':
    main()
