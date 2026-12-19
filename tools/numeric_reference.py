"""Independent finite-input checks of std.numeric through the public JX CLI."""
import argparse
from decimal import Decimal, localcontext
import json
import math
from pathlib import Path
import random
import subprocess
import tempfile

IMPORT = ('import {sum,dot,mean,variance,stddev,matmul,solve,fft,ifft,trapezoid,interpolate} '
          'from "std.numeric"\n')
LIMITS = {"statistics": 5e-14, "grid": 5e-14, "matmul": 0.0, "solve": 1e-12,
          "fft": 2e-12, "roundtrip": 5e-12}


class Checks:
    def __init__(self, jx, path):
        self.jx = jx
        self.path = path
        self.rng = random.Random(317)
        self.errors = {key: [] for key in LIMITS}

    def run(self, source):
        self.path.write_text(IMPORT + source, encoding="utf-8")
        out = subprocess.check_output([self.jx, "run", self.path], text=True)
        return [json.loads(line) for line in out.splitlines()]

    def compare(self, key, error):
        if not math.isfinite(error) or error > LIMITS[key]:
            raise ValueError(f"{key}: {error} exceeds {LIMITS[key]}")
        self.errors[key].append(error)

    def vector(self, size):
        return [self.rng.uniform(-1, 1) for _ in range(size)]

    def statistics(self):
        source, expected = [], []
        for size in (2, 3, 7, 16, 31, 64, 127):
            for scale, offset in ((1, 0), (1e45, 0), (1, 1e14), (1e-45, 0)):
                a = [offset + scale * x for x in self.vector(size)]
                b = self.vector(size)
                x = list(map(Decimal.from_float, a))
                y = list(map(Decimal.from_float, b))
                total = sum(x)
                mean = total / size
                prod = [u*v for u, v in zip(x, y)]
                squares = sum((u - mean)**2 for u in x)
                var = squares / (size-1)
                expected.extend([(total, sum(map(abs, x))), (sum(prod), sum(map(abs, prod))),
                                 (mean, sum(map(abs, x))/size), (var, var),
                                 ((squares/size).sqrt(), (squares/size).sqrt())])
                source.append(f"{{const x={a}; const y={b}; "
                              "print(JSON.stringify([sum(x),dot(x,y),mean(x),"
                              "variance(x,1),stddev(x,0)]))}")
        actual = (v for row in self.run("\n".join(source)) for v in row)
        for (ref, norm), got in zip(expected, actual, strict=True):
            self.compare("statistics", abs(got - float(ref)) / max(1e-300, float(norm)))

    def matrices(self):
        for m, k, n in [(1, 3, 4), (3, 8, 17), (4, 8, 8), (7, 13, 9), (17, 31, 15),
                        (11, 12, 23), (31, 31, 31), (64, 64, 64)]:
            a, b = self.vector(m*k), self.vector(k*n)
            result, = self.run(f"print(JSON.stringify(matmul({a},{b},{m},{k},{n})))")
            expected = []
            for i in range(m):
                for j in range(n):
                    # Keep exactly the public per-cell accumulation order.
                    s = 0.0
                    for p in range(k):
                        s += a[i*k+p] * b[p*n+j]
                    expected.append(s)
            for value, ref in zip(result, expected, strict=True):
                self.compare("matmul", abs(value-ref))

        for n in (1, 2, 3, 7, 16, 31, 64):
            a, b = self.vector(n*n), self.vector(n)
            for i in range(n):
                a[i*n+i] += n+1
            # Reverse rows to force pivots without changing conditioning.
            a = [v for i in reversed(range(n)) for v in a[i*n:(i+1)*n]]
            x, = self.run(f"print(JSON.stringify(solve({a},{b})))")
            if len(x) != n:
                raise ValueError("solution length")
            rows = [a[i*n:(i+1)*n] for i in range(n)]
            norm = max(math.fsum(map(abs, row)) for row in rows)
            denom = norm * max(map(abs, x)) + max(map(abs, b))
            for row, rhs in zip(rows, b):
                residual = math.fsum([u*v for u, v in zip(row, x)] + [-rhs])
                self.compare("solve", abs(residual) / denom)

    def grid(self):
        for n in (2, 7, 31, 100):
            x = [i + self.rng.uniform(0, 0.5) for i in range(n)]
            y = self.vector(n)
            p = [self.rng.uniform(x[0], x[-1]) for _ in range(20)]
            out = self.run(f"const x={x}\nconst y={y}\nprint(trapezoid(x,y))\n"
                           f"for t in {p} {{print(interpolate(x,y,t))}}")
            dx, dy = [list(map(Decimal.from_float, seq)) for seq in (x, y)]
            area = sum((dx[i]-dx[i-1])*(dy[i]+dy[i-1])/2 for i in range(1,n))
            self.compare("grid", abs(out[0] - float(area)) / max(1, abs(float(area))))
            for t, value in zip(p, out[1:], strict=True):
                j = next(i for i in range(1,n) if x[i] >= t)
                d = Decimal.from_float(t)
                ref = (dy[j]*(d-dx[j-1]) + dy[j-1]*(dx[j]-d)) / (dx[j]-dx[j-1])
                self.compare("grid", abs(value - float(ref)))

    def spectra(self):
        for n in (1, 2, 3, 4, 5, 13, 16, 17, 31, 32, 47, 49, 50, 51, 63, 64,
                  65, 71, 72, 83, 97, 127, 128, 129, 251, 256, 257, 509, 1009, 1024):
            a, b = self.vector(n), self.vector(n)
            spectrum, restored = self.run(
                f"const f=fft({a},{b})\nprint(JSON.stringify(f))\n"
                "print(JSON.stringify(ifft(f.real,f.imag)))")
            x = [complex(r, i) for r, i in zip(a, b)]
            norm = max(1, math.fsum(abs(v) for v in x))
            scale = max(1, max(map(abs, x)))
            roots = [complex(math.cos(-math.tau*i/n), math.sin(-math.tau*i/n)) for i in range(n)]
            for col in ("real", "imag"):
                if len(spectrum[col]) != n or len(restored[col]) != n:
                    raise ValueError(f"incorrect transform length {n}")
            for k in range(n):
                products = [v * roots[(k*j) % n] for j, v in enumerate(x)]
                ref = complex(math.fsum(p.real for p in products), math.fsum(p.imag for p in products))
                got = complex(spectrum["real"][k], spectrum["imag"][k])
                back = complex(restored["real"][k], restored["imag"][k])
                self.compare("fft", abs(got - ref) / norm)
                self.compare("roundtrip", abs(back - x[k]) / scale)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("jx", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp, localcontext() as ctx:
        ctx.prec = 100
        checks = Checks(args.jx, Path(tmp)/"reference.jx")
        checks.statistics()
        checks.grid()
        checks.matrices()
        checks.spectra()
        for key, errors in checks.errors.items():
            print(f"{key:12} {len(errors):6} values, max {max(errors):.6g}, limit {LIMITS[key]:.0e}")


if __name__ == "__main__":
    main()
