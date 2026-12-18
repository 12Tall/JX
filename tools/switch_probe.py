"""Compare call layout limits and JSON diagnostics outside the CLI census."""
import argparse
from collections import Counter
import json
from pathlib import Path
import subprocess
import tempfile

from backend_probe import check_elf, run
from benchmark import JX
from reuse import check, digest


BACKENDS = {"rust-aot": "--aot=strict", "jx-aot": "--backend=jx"}
JSON = "--diagnostic=json"
LIMIT_MESSAGE = "JX backend: parameter list exceeds frame limits"


def success(proc, expected=b""):
    check(proc.returncode == 0 and proc.stdout == expected and not proc.stderr,
          f"expected {expected!r}, got {proc.returncode}, {proc.stdout[:100]!r}, {proc.stderr[:256]!r}")


def diagnostic(proc, mode, phase, code, line, columns, stdout=b""):
    check(proc.returncode == 1 and proc.stdout == stdout and len(proc.stderr.splitlines()) == 1,
          f"expected one {mode} {phase} diagnostic, got {proc.returncode}, {proc.stderr[:256]!r}")
    data = json.loads(proc.stderr)
    required = dict(mode=mode, phase=phase, code=code, source="main.jx", line=line)
    check(isinstance(data, dict) and required.items() <= data.items()
          and data.get("column") in columns and isinstance(data.get("message"), str)
          and data["message"], f"unexpected {mode} diagnostic: {data}")
    return data


def compile_case(jx, cwd, mode):
    exe = cwd / mode
    result, _ = run([jx, JSON, "build", "main.jx", BACKENDS[mode], "-o", exe.name],
                    cwd, isolated=mode == "jx-aot")
    if result.returncode:
        check(not exe.exists(), f"{mode} left an output after rejecting the input")
    else:
        success(result)
        check(exe.is_file() and check_elf(exe), f"missing or unexpected {mode} ELF")
    return result, exe


def width_case(jx, cwd, count, *, defaults=False):
    # Use both ends of the argument area. For defaults, omit every argument,
    # including the last one, which is controlled by the final mask word.
    values = ["1"] + ["0"] * (count - 2) + ["41"]
    params = ",".join(f"a{i}:i32" + (f"={value}" if defaults else "")
                      for i, value in enumerate(values))
    args = "" if defaults else ",".join(values)
    source = cwd / "main.jx"
    source.write_text(f"fn wide({params}):i32 => a0+a{count-1}\nprint(wide({args}))\n",
                      encoding="utf-8")
    slots = count + ((count + 31) // 32 if defaults else 0)
    row = dict(parameters=count, defaults=defaults, slots=slots, status="match")
    vm, _ = run([jx, JSON, "run", source.name], cwd)
    success(vm, b"42\n")
    for mode in BACKENDS:
        result, exe = compile_case(jx, cwd, mode)
        if result.returncode:
            check(mode == "jx-aot" and slots > 4096, f"unexpected rejection: {result.stderr[:256]!r}")
            data = diagnostic(result, mode, "compile", "JX0000", 2, (7,))
            check(data["message"] == LIMIT_MESSAGE, f"unexpected rejection: {data}")
            row.update(status="rust-only", diagnostic=data)
        else:
            output, _ = run([exe], cwd)
            success(output, vm.stdout)
    return row


def compile_errors(jx, cwd):
    # The Rust lowerer currently points at the operator or call, the JX
    # lowerer at the operand. Keep both coordinates visible in the report.
    cases = [
        ("name", "print(missing)", "JX2003", 1, (7,)),
        ("syntax", "print(1", "JX2004", 1, (8,)),
        ("operand", "fn f(x:i32):i32 {return x + true}\nprint(f(1))", "JX2005", 1, (27, 29)),
        ("argument", "fn f(x:i32):i32 => x\nprint(f(true))", "JX2005", 2, (7, 9)),
    ]
    rows = {}
    for name, text, code, line, columns in cases:
        (cwd / "main.jx").write_text(text, encoding="utf-8")
        rows[name] = {}
        for mode in BACKENDS:
            result, _ = compile_case(jx, cwd, mode)
            data = diagnostic(result, mode, "compile", code, line, columns)
            rows[name][mode] = {k: data[k] for k in ("code", "line", "column", "message")}
    return rows


def runtime_error(jx, cwd):
    source = cwd / "main.jx"
    source.write_text("fn f(x:i32):i32 {return 5%x}\nprint(f(2))\nprint(f(0))\n", encoding="utf-8")
    outputs = {}
    for mode, flags in (("vm", []), ("jit", ["--jit"]), ("jit-hot", ["--jit-hot=2"])):
        outputs[mode], _ = run([jx, JSON, "run", source.name, *flags], cwd)
    for mode in BACKENDS:
        result, _ = compile_case(jx, cwd, mode)
        success(result)
    source.unlink()
    for mode in BACKENDS:
        outputs[mode], _ = run([cwd / mode], cwd)
    reports = {}
    for mode, output in outputs.items():
        data = diagnostic(output, mode, "runtime", "JX1002", 1, (26,), b"1\n")
        reports[mode] = {k: data[k] for k in ("source", "line", "column", "code", "message", "hint")}
        check(reports[mode] == reports["vm"], f"runtime diagnostic mismatch: {mode}")
    return reports


def probe(jx):
    fingerprint = digest(jx.read_bytes())
    report = {"cli_sha256": fingerprint, "width": []}
    with tempfile.TemporaryDirectory() as tmp:
        report["compile_errors"] = compile_errors(jx, Path(tmp))
        report["runtime_error"] = runtime_error(jx, Path(tmp))
    for count, defaults in [(4096, False), (4097, False), (3971, True), (3972, True)]:
        with tempfile.TemporaryDirectory() as tmp:
            row = width_case(jx, Path(tmp), count, defaults=defaults)
            report["width"].append(row)
    check(digest(jx.read_bytes()) == fingerprint, "CLI changed during probe")
    report["counts"] = dict(Counter(row["status"] for row in report["width"]))
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jx", type=Path, default=JX)
    parser.add_argument("--out", type=Path, required=True, help="new JSON report")
    args = parser.parse_args()
    try:
        report = probe(args.jx.resolve(strict=True))
        with args.out.open("x", encoding="utf-8") as out:
            json.dump(report, out, indent=2)
            out.write("\n")
    except (OSError, ValueError, KeyError, subprocess.SubprocessError) as error:
        parser.exit(1, f"switch probe failed: {error}\n")
    print(report["counts"])
    return 2 if "rust-only" in report["counts"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
