"""Verify the checked-in binary64 vectors with MPFR on Linux x86-64."""
import argparse
from contextlib import contextmanager
import ctypes as c
from ctypes.util import find_library
import math
from pathlib import Path
import random
import struct
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "tests/fixtures/elementary.tsv"
NAMES = "sin cos tan asin acos atan atan2 exp exp2 expm1 log ln log2 log10 log1p".split()
INF = math.inf


class Number(c.Structure):
    # MPFR's __mpfr_struct on LP64. Only libmpfr accesses the fields.
    _fields_ = [("prec", c.c_long), ("sign", c.c_int),
                ("exp", c.c_long), ("limbs", c.POINTER(c.c_ulong))]


def bits(x):
    return struct.pack(">d", x).hex() if not math.isnan(x) else "nan"


@contextmanager
def reference():
    lib = c.CDLL(find_library("mpfr") or "libmpfr.so.6")
    lib.mpfr_init2.restype = None
    lib.mpfr_clear.restype = None
    lib.mpfr_get_d.restype = c.c_double
    a, b, result = map(c.pointer, (Number(), Number(), Number()))
    for v in (a, b, result):
        lib.mpfr_init2(v, c.c_long(256))

    def evaluate(name, x, y):
        func = getattr(lib, "mpfr_" + ("log" if name == "ln" else name))
        lib.mpfr_set_d(a, c.c_double(x), 0)
        args = [result, a]
        if y is not None:
            lib.mpfr_set_d(b, c.c_double(y), 0)
            args.append(b)
        # Both directed bounds must round to the same nearest-even double.
        func(*args, 3)  # MPFR_RNDD
        lo = lib.mpfr_get_d(result, 0)
        func(*args, 2)  # MPFR_RNDU
        hi = lib.mpfr_get_d(result, 0)
        if bits(lo) != bits(hi):
            raise ValueError(f"ambiguous rounding for {name}({x}, {y})")
        return lo

    try:
        yield evaluate
    finally:
        for v in (a, b, result):
            lib.mpfr_clear(v)


def verify_table():
    from decimal import Decimal, localcontext

    def atan_inv(n):
        x = Decimal(1) / n
        return sum((-1)**k * x**(2*k+1) / (2*k+1) for k in range(340))

    with localcontext() as ctx:
        ctx.prec = 440
        pi = 16 * atan_inv(5) - 4 * atan_inv(239)
        fixed = int(2**1281 / pi)
    table = (ROOT / "src/stdlib/elementary.S").read_text().split(".Lmath_two_over_pi:")[1]
    limbs = [int(line.split()[1], 16) for line in table.split(".Lmath_end:")[0].splitlines()
             if line.strip().startswith(".quad")]
    if limbs != [(fixed >> (64*i)) & (2**64-1) for i in range(20)]:
        raise ValueError("incorrect 2/pi table")


def edges(name):
    tiny = math.ulp(0.0)
    largest = math.nextafter(INF, 0.0)
    base = [0.0, -0.0, INF, -INF, math.nan, tiny, -tiny, 1.0, -1.0]
    if name == "atan2":
        for y in base:
            for x in base[:5] + base[-2:]:
                yield y, x
        yield largest, tiny
        yield -tiny, largest
        return
    values = base + [0.25, -0.25, 0.5, -0.5, 2.0, -2.0, largest, -largest,
                     1e-20, -1e-20, 2.0**-1022, math.nextafter(2.0**-1022, 0.0)]
    boundaries = [1.0, -1.0]
    if name in ("sin", "cos", "tan"):
        boundaries += [0.5, math.pi/4, math.pi/2, -math.pi/2, math.pi, 2.0**63]
        values += [1e300, -1e300, 1e20, -1e20]
    if name in ("exp", "expm1"):
        boundaries += [0.5, -0.5, 709.782712893384, -745.1332191019411]
    if name == "exp2":
        boundaries += [-1075.0, -1074.0, -1022.0, 1023.0, 1024.0]
    if name == "log1p":
        boundaries += [0.25, -0.25]
    for x in boundaries:
        values.extend([math.nextafter(x, -INF), x, math.nextafter(x, INF)])
    for x in {bits(v): v for v in values}.values():
        yield x, None


def samples(name, n):
    rng = random.Random(893)

    def wide():
        return struct.unpack(">d", rng.randbytes(8))[0]

    for i in range(n):
        if name == "atan2":
            yield wide(), wide()
            continue
        if i % 3 == 0:
            x = wide()
        elif i % 3 == 1:
            x = rng.uniform(-1, 1)
        elif name in ("exp", "expm1"):
            x = rng.uniform(-746, 710)
        elif name == "exp2":
            x = rng.uniform(-1076, 1025)
        elif name in ("sin", "cos", "tan"):
            x = math.ldexp(rng.uniform(-1, 1), rng.randrange(1, 1025))
        else:
            x = abs(wide())
        yield x, None


def neighbors(name):
    """Probe both sides of quadrant, scaling and endpoint transitions."""
    def adjacent(points):
        for x in points:
            for v in (math.nextafter(x, -INF), x, math.nextafter(x, INF)):
                yield v, None

    powers = (math.ldexp(1.0, e) for e in range(-1074, 1024))
    if name in ("sin", "cos", "tan"):
        yield from adjacent(i * math.pi / 2 for i in range(-512, 513))
        yield from adjacent(math.ldexp(math.pi / 4, i) for i in range(1025))
    elif name in ("exp", "exp2", "expm1"):
        scale = 1.0 if name == "exp2" else math.log(2)
        yield from adjacent(i * scale / 2 for i in range(-2152, 2051))
    elif name == "atan2":
        for x in powers:
            yield x, 1.0
            yield 1.0, -x
    elif name in ("asin", "acos", "atan"):
        yield from adjacent(sign * (1.0 - math.ldexp(1.0, -e))
                            for e in range(1, 54) for sign in (-1, 1))
    else:
        yield from adjacent(powers)


def probe(jx, name, cases, evaluate):
    def literal(v):
        expr = {"nan": "0.0/0.0", "inf": "1.0/0.0", "-inf": "-1.0/0.0"}.get(repr(v), repr(v))
        return f"f64({expr})"

    worst = 0
    with tempfile.TemporaryDirectory() as d:
        path = Path(d) / "math.jx"
        for start in range(0, len(cases), 256):
            batch = cases[start:start+256]
            source = [f'import {{ {name}, isNegativeZero }} from "std.math"']
            for i, (x, y) in enumerate(batch):
                args = literal(x) if y is None else f"{literal(x)}, {literal(y)}"
                source += [f"const z{i} = {name}({args})", f"print(z{i}, isNegativeZero(z{i}))"]
            path.write_text("\n".join(source))
            lines = subprocess.check_output([jx, "run", path], text=True).splitlines()
            for (x, y), line in zip(batch, lines, strict=True):
                value, negative = line.split()
                actual = float(value)
                if negative == "true":
                    if actual != 0.0:
                        raise ValueError(f"invalid negative zero flag for {value}")
                    actual = -0.0
                elif negative != "false":
                    raise ValueError(f"invalid flag {negative}")
                expected = evaluate(name, x, y)
                if bits(actual) == bits(expected):
                    continue
                if (not math.isfinite(actual) or not math.isfinite(expected) or
                        expected == 0 or abs(int(bits(actual), 16) - int(bits(expected), 16)) > 1):
                    raise ValueError(f"{name}({x}, {y}): {actual} vs {expected}")
                worst = 1
    print(f"{name:6} {len(cases):6} cases, max {worst} ULP", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true")
    parser.add_argument("--probe", type=Path)
    parser.add_argument("--samples", type=int, default=1000, help="random samples per function")
    parser.add_argument("--neighbors", action="store_true", help="also check adjacent doubles")
    args = parser.parse_args()
    if args.samples < 0 or (args.neighbors and not args.probe):
        parser.error("use nonnegative --samples and supply --probe for --neighbors")
    verify_table()
    with reference() as evaluate:
        rows = []
        for name in NAMES:
            for x, y in edges(name):
                second = repr(y) if y is not None else "-"
                rounded = bits(evaluate(name, x, y))
                rows.append(f"{name}\t{x!r}\t{second}\t{rounded}\n")
        if args.write:
            FIXTURE.write_text("".join(rows))
        elif FIXTURE.read_text() != "".join(rows):
            raise ValueError("fixture drift")
        print(f"{len(rows)} vectors, 2/pi verified")
        if args.probe:
            for name in NAMES:
                cases = [*edges(name), *samples(name, args.samples)]
                if args.neighbors:
                    cases.extend(neighbors(name))
                probe(args.probe, name, cases, evaluate)


if __name__ == "__main__":
    main()
