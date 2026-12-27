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
export fn greet(name: string): string => "你好 " + name
export fn pick(names: string, i: i32): string { let all = [names + "!"]; return all[i] }
export fn scale(xs: f64[], by: f64): f64[] { for i in 0..xs.length { xs[i] = xs[i] * by }; return xs }
export fn tag(names: string[], mark: string = names[0] + "!", start: i32 = 0): string[] { for i in start..names.length { names[i] = names[i] + mark }; return names }
struct Item { name: string, weight: f64, parts: Item[] }
let root = Item { name: "root", weight: 0.5, parts: [] }
export fn put(name: string, weight: f64): i32 { root.parts.push(Item { name, weight, parts: [] }); return root.parts.length }
export fn wrap(depth: i32): string { let top = root; for i in 0..depth { top = Item { name: "w", weight: f64(i), parts: [top] } }; if (depth > 1) { root.parts.push(top) }; return String(top) }
interface Shape { area(): f64 }
class Rect(w: f64, h: f64) : Shape { area(): f64 => w * h }
class Box(d: f64, w: f64, inside: Shape[] = []) : Rect(w, w) { override area(): f64 { let sum = super.area() * d; for s in inside { sum += s.area() }; return sum } }
export fn area(n: i32, side: f64): f64 { let top: Shape = Rect(side, 0.5); for i in 0..n { top = Box(2.0, side, [top]) }; return top.area() }
"""


def build(jx, output):
    windows = output.suffix == '.dll'
    with tempfile.TemporaryDirectory() as tmp:
        (Path(tmp) / 'main.jx').write_text(SOURCE, encoding='utf-8')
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
    length = ctypes.c_size_t()
    library.jxrt_free.argtypes, library.jxrt_free.restype = (ctypes.c_void_p,), None
    library.jx_greet.argtypes = (ctypes.c_char_p, ctypes.c_size_t, ctypes.POINTER(ctypes.c_size_t))
    library.jx_greet.restype = ctypes.c_void_p
    name = 'a\0甲'.encode()
    text = library.jx_greet(name, len(name), length)
    assert ctypes.string_at(text, length.value).decode() == '你好 a\0甲'
    library.jxrt_free(text)
    doubles = ctypes.POINTER(ctypes.c_double)
    library.jx_scale.argtypes = (doubles, ctypes.c_size_t, ctypes.c_double, ctypes.POINTER(ctypes.c_size_t))
    library.jx_scale.restype = doubles
    for count in (0, 1, 1025):
        values = (ctypes.c_double * count)(*range(count))
        result = library.jx_scale(values, count, 0.5, length)
        assert result[:length.value] == [i * 0.5 for i in range(count)]
        assert list(values) == list(range(count))
        library.jxrt_free(result)
    pointers, lengths = ctypes.POINTER(ctypes.c_char_p), ctypes.POINTER(ctypes.c_size_t)
    tag_1, tag = library.jx_tag_1, library.jx_tag
    results = [ctypes.POINTER(lengths), lengths]
    tag_1.argtypes = [pointers, lengths, ctypes.c_size_t, *results]
    tag.argtypes = [pointers, lengths, ctypes.c_size_t, ctypes.c_char_p, ctypes.c_size_t,
                    ctypes.c_int32, *results]
    tag_1.restype = tag.restype = ctypes.POINTER(ctypes.c_void_p)
    names = ['甲', '', 'b\0c']
    encoded = [name.encode() for name in names]
    data, sizes = (ctypes.c_char_p * 3)(*encoded), (ctypes.c_size_t * 3)(*map(len, encoded))
    result_sizes = lengths()
    for function, extra, expected in (
            (tag_1, (), [name + '甲!' for name in names]),
            (tag, (b'?', 1, 2), names[:2] + ['b\0c?'])):
        result = function(data, sizes, 3, *extra, result_sizes, length)
        assert [ctypes.string_at(result[i], result_sizes[i]).decode()
                for i in range(length.value)] == expected
        library.jxrt_free(result)
    library.jx_put.argtypes = (ctypes.c_char_p, ctypes.c_size_t, ctypes.c_double)
    library.jx_wrap.argtypes, library.jx_wrap.restype = (ctypes.c_int32, lengths), ctypes.c_void_p
    assert library.jx_put('甲'.encode(), 3, 1.25) == 1
    text = library.jx_wrap(1, length)
    assert ctypes.string_at(text, length.value).decode() == (
        'Item {name: w, weight: 0, parts: [Item {name: root, weight: 0.5, '
        'parts: [Item {name: 甲, weight: 1.25, parts: []}]}]}')
    library.jxrt_free(text)
    library.jx_area.argtypes, library.jx_area.restype = (ctypes.c_int32, ctypes.c_double), ctypes.c_double
    assert [library.jx_area(n, 3) for n in (0, 1, 100)] == [1.5, 19.5, 1801.5]
    for name in ('jxrt_init', 'main'):
        assert not hasattr(library, name), name
    library.jx_add(2**31 - 1, 1)
    sys.exit('the overflow did not end the process')


def errors(path):
    """Failed calls return, and the library stays usable."""
    library = ctypes.CDLL(str(path))
    library.jxrt_error.restype = ctypes.c_char_p
    library.jxrt_free.argtypes, library.jxrt_free.restype = (ctypes.c_void_p,), None
    library.jx_pick.argtypes = (ctypes.c_char_p, ctypes.c_size_t, ctypes.c_int32,
                                ctypes.POINTER(ctypes.c_size_t))
    library.jx_pick.restype = ctypes.c_void_p
    library.jxrt_return_errors()
    length = ctypes.c_size_t()
    for _ in range(1000):
        assert library.jx_add(2**31 - 1, 1) == 0
        assert library.jxrt_error() == b'main.jx:3:59: i32 overflow'
        assert library.jx_pick(b'ab', 2, 1, length) is None and length.value == 0
        assert library.jxrt_error() == b'main.jx:7:86: index out of bounds'
        text = library.jx_pick(b'ab', 2, 0, length)
        assert library.jxrt_error() is None and ctypes.string_at(text, length.value) == b'ab!'
        library.jxrt_free(text)
    library.jx_wrap.argtypes = (ctypes.c_int32, ctypes.POINTER(ctypes.c_size_t))
    library.jx_wrap.restype = ctypes.c_void_p
    # The nesting is far deeper than the C stack of a Windows program.
    for depth in (2, 100000):
        assert library.jx_wrap(depth, length) is None
        error = library.jxrt_error()
        assert error.endswith(b': array push would create a cycle'), error
    library.jx_area.argtypes, library.jx_area.restype = (ctypes.c_int32, ctypes.c_double), ctypes.c_double
    assert library.jx_area(2000, 1) == 0 and library.jxrt_error().endswith(b': call depth exceeded')
    assert library.jx_area(1, 1) == 2.5 and library.jxrt_error() is None
    assert library.jx_add(1, 2) == 3 and library.jx_count() == 1001


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=('build', 'check', 'call', 'errors'))
    parser.add_argument('library', type=Path)
    parser.add_argument('--jx', type=Path)
    args = parser.parse_args()
    path = args.library.resolve()
    if args.mode == 'build':
        return build(args.jx.resolve(strict=True), path)
    if args.mode == 'call':
        return call(path)
    if args.mode == 'errors':
        return errors(path)
    # An uncaught JX error ends the host, so call from a second process.
    result = subprocess.run([sys.executable, '-B', __file__, 'call', path],
                            capture_output=True, text=True, encoding='utf-8', timeout=60)
    observed = (result.returncode, result.stdout, result.stderr)
    if observed != (1, 'start\n', 'main.jx:3:59: i32 overflow\n'):
        sys.exit(f'unexpected result: {observed!r}')
    result = subprocess.run([sys.executable, '-B', __file__, 'errors', path],
                            capture_output=True, text=True, encoding='utf-8', timeout=60)
    observed = (result.returncode, result.stdout, result.stderr)
    if observed != (0, 'start\n', ''):
        sys.exit(f'unexpected result with returned errors: {observed!r}')
    print('loaded', path.name)


if __name__ == '__main__':
    main()
