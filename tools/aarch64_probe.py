"""Cross-build Linux AArch64 programs and compare QEMU with the JX VM."""
import argparse
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
from typing import NamedTuple

from backend_probe import run
from benchmark import JX
from reuse import check, digest


class Case(NamedTuple):
    name: str
    source: str
    stdout: bytes
    stderr: bytes = b""


EXAMPLES = Path(__file__).resolve().parents[1] / "examples"


CASES = (
    Case("arithmetic", "fn math(x:i32,y:i32):i32 => (x-y)*y+x%y\nprint(math(-13,5))\n", b"-93\n"),
    Case("branch", "fn pick(x:i32):i32 {if (x<0) {return 11} return 22}\n"
         "print(pick(-1))\nprint(pick(0))\n", b"11\n22\n"),
    Case("calls", "fn add(x:i32,y:i32):i32 => x+y\n"
         "fn outer(x:i32):i32 => add(x,1)+add(x,3)\nprint(outer(19))\n", b"42\n"),
    Case("remainder", "fn f(x:i32):i32 {return 5%x}\nprint(f(2))\nprint(f(0))\n",
         b"1\n", b"main.jx:1:26: remainder by zero\n"),
    Case("overflow", "fn inc(x:i32):i32 => x+1\nprint(inc(2147483647))\n",
         b"", b"main.jx:1:23: i32 overflow\n"),
    Case("globals", "let a:i32=1;fn add(b:i32):i32 {a=a+b;return a}\nprint(add(3),add(2),a)\n",
         b"4 6 6\n"),
    Case("output", "print(-2147483648, 0, 2147483647, true, false)\nprint()\n",
         b"-2147483648 0 2147483647 true false\n\n"),
    Case("loop", "fn sum(n:i32):i32 {let s=0;for i in 0..n {s=s+i} return s}\nprint(sum(10))\n",
         b"45\n"),
    Case("tail", "fn even(n:i32):bool => n==0 ? true : odd(n-1)\n"
         "fn odd(n:i32):bool => n==0 ? false : even(n-1)\nprint(even(1000000))\n", b"true\n"),
    Case("depth", "fn f(n:i32):i32 {if n==0 {return 1} return 1+f(n-1)}\n"
         "print(f(1023))\nprint(f(1024))\n", b"1024\n", b"main.jx:1:46: call depth exceeded\n"),
    Case("multiply", "fn f(n:i32):i32=>n*2\nprint(f(-1073741824))\nprint(f(1073741824))\n",
         b"-2147483648\n", b"main.jx:1:19: i32 overflow\n"),
    Case("shift", "fn f(n:i32):i32=>4<<n\nprint(f(-1))\n",
         b"", b"main.jx:1:19: shift count must be in 0..31\n"),
    Case("samples", (EXAMPLES / "cross_target.jx").read_text(encoding="utf-8"),
         b"784 false 41 4 5 39\n39 40 true false 8\n4 2 -5 9 9 true true\ntrue true\n"),
    Case("methods", (EXAMPLES / "methods.jx").read_text(encoding="utf-8"), b"true 42\n3\n"),
    Case("borrow", (EXAMPLES / "borrow_calls.jx").read_text(encoding="utf-8"), b"22 15\n42\n"),
    Case("dispatch", "interface Step { apply(n:i32):i32 }\n"
         "class Add(delta:i32) : Step { apply(n:i32):i32 => n+delta }\n"
         "class Mul(factor:i32) : Step { apply(n:i32):i32 => n*factor }\n"
         "fn run(s:Step,n:i32):i32 => s.apply(n)\nprint(run(Add(2),5),run(Mul(3),5))\n",
         b"7 15\n"),
    Case("growth", "const xs:i32[]=[]; const alias=xs\n"
         "for i in 0..4097 {xs.push(i*3)}\nxs[0]=-1; alias[2048]+=1\n"
         "const flags:bool[]=[false]; flags.push(true); flags[0]=flags.pop()\n"
         "print(alias.length,alias[0],xs[2048],alias.pop(),xs.length,flags[0])\n",
         b"4097 -1 6145 12288 4096 true\n"),
    Case("index", "const a:i32[]=[1,2]; print(a[0]); print(a[-1])\n",
         b"1\n", b"main.jx:1:45: index out of bounds\n"),
    Case("store", "const a:[i32;2]=[1,2]; a[2]=3\n",
         b"", b"main.jx:1:24: index out of bounds\n"),
    Case("empty", "const a:i32[]=[]; print(a.pop())\n",
         b"", b"main.jx:1:27: cannot pop an empty array\n"),
    Case("clamp", "import {clamp} from 'std.math'; print(clamp(1,3,2))\n",
         b"", b"main.jx:1:39: invalid clamp bounds\n"),
    Case("absolute", "import {abs} from 'std.math'; print(abs(-2147483648))\n",
         b"", b"main.jx:1:37: i32 overflow\n"),
)


def inspect_elf(data):
    check(len(data) >= 64, "truncated ELF")
    ident, kind, cpu, version, entry, ph, sh, flags, *sizes = struct.unpack_from(
        "<16sHHIQQQI6H", data)
    check(ident == b"\x7fELF\x02\x01\x01" + bytes(9) and (kind, cpu, version, flags) == (2, 183, 1, 0),
          "expected little-endian AArch64 ELF64 ET_EXEC")
    count = sizes[2]
    start = 64 + count * 56
    check(count in (2, 3) and len(data) >= start + 4 and (ph, sh) == (64, 0)
          and sizes == [64, 56, count, 0, 0, 0], "unexpected ELF tables")
    segment, perms, offset, base, _, file_size, mem_size, align = struct.unpack_from("<II6Q", data, ph)
    check((segment, perms, offset) == (1, 5, 0) and file_size == mem_size == len(data)
          and align == 65536 and base > 0 and base % align == 0 and base + mem_size <= 1 << 64,
          "expected one 64 KiB aligned RX PT_LOAD")
    check(entry == base + start, "entry must point to the first instruction")
    stack = struct.unpack_from("<II6Q", data, ph + 56)
    check(stack[:2] == (0x6474e551, 6) and not any(stack[2:7]), "expected RW PT_GNU_STACK")
    arena = 0
    if count == 3:
        rw = struct.unpack_from("<II6Q", data, ph + 112)
        arena = 8 << 20
        check(rw == (1, 6, 0, 0x90000000, 0x90000000, 0, arena, align)
              and base + mem_size <= rw[3], "expected separate zero-fill aggregate arena")
    return dict(machine="AArch64", entry=entry, rx_base=base, alignment=align, stack="RW",
                dynamic=False, symbols=0, relocations=0, arena_bytes=arena,
                bytes=len(data), sha256=digest(data))


def run_case(jx, qemu, cwd, case):
    source, exe = cwd / "main.jx", cwd / "app"
    source.write_bytes(case.source.encode())
    vm, _ = run([jx, "run", source.name], cwd)
    expected = (int(bool(case.stderr)), case.stdout, case.stderr)
    check((vm.returncode, vm.stdout, vm.stderr) == expected, f"{case.name}: unexpected VM result {vm}")
    build, _ = run([jx, "build", source.name, "--backend=jx", "--target=aarch64-linux",
                    "-o", exe.name], cwd)
    check((build.returncode, build.stdout, build.stderr) == (0, b"", b""),
          f"{case.name}: unexpected build result {build}")
    elf = inspect_elf(exe.read_bytes())
    source.unlink()
    guest, _ = run([qemu, exe], cwd)
    check((guest.returncode, guest.stdout, guest.stderr) == (vm.returncode, vm.stdout, vm.stderr),
          f"{case.name}: QEMU differs from VM {guest}")
    return dict(name=case.name, source=case.source, elf=elf, status="match", exit_code=guest.returncode,
                stdout=guest.stdout.decode(), stderr=guest.stderr.decode())


def probe(jx, qemu):
    cli_sha, qemu_sha = digest(jx.read_bytes()), digest(qemu.read_bytes())
    with tempfile.TemporaryDirectory() as tmp:
        version, _ = run([qemu, "--version"], Path(tmp))
    check(version.returncode == 0 and version.stdout.startswith(b"qemu-aarch64 version "),
          f"expected qemu-aarch64, got {version}")
    rows = []
    for case in CASES:
        with tempfile.TemporaryDirectory() as tmp:
            rows.append(run_case(jx, qemu, Path(tmp), case))
    check(digest(jx.read_bytes()) == cli_sha and digest(qemu.read_bytes()) == qemu_sha,
          "CLI or QEMU changed during probe")
    host = os.uname()
    return dict(target="aarch64-linux", host=[host.sysname, host.release, host.machine],
                cli_sha256=cli_sha, qemu_sha256=qemu_sha, qemu=version.stdout.decode().splitlines()[0],
                cases=rows, counts={"match": len(rows)})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jx", type=Path, default=JX)
    parser.add_argument("--qemu", default="qemu-aarch64", help="path or command on PATH")
    parser.add_argument("--out", type=Path, required=True, help="new JSON report")
    args = parser.parse_args()
    try:
        qemu = shutil.which(args.qemu)
        check(qemu, f"cannot find executable {args.qemu}")
        report = probe(args.jx.resolve(strict=True), Path(qemu).resolve(strict=True))
        with args.out.open("x", encoding="utf-8") as out:
            json.dump(report, out, indent=2)
            out.write("\n")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"AArch64 probe failed: {error}\n")
    print(report["counts"])


if __name__ == "__main__":
    main()
