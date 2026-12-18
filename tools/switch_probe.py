"""Compare strict backend coverage, call limits and diagnostics outside the CLI census."""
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
WIDTH_GROUPS = {
    "vm_rust_aot_jx_aot": (
        True, ((4096, False), (4097, False), (3971, True), (3972, True))),
    "vm_jx_aot_without_rust": (
        False, ((16384, False), (16385, False), (15887, True), (15888, True))),
}

# The VM and strict Rust executable must both produce the pinned output.
# An accepted JX build has the same contract. Only the specified compile
# diagnostic can be classified as a coverage gap rather than a probe failure.
ARRAY_WRITE = "xs[0]=-1\nprint(xs[0]>>>1)\n"
STRICT_CASES = {
    "typed_i64_array": (
        "const xs:[i64;1]=[i64(1)]\n" + ARRAY_WRITE,
        b"9223372036854775807\n", "JX2005", 2, 7, "JX backend: expected i64, got i32"),
    "interface_conditional": (
        "interface R { get():i32 }\n"
        "class A:R { get()=>1 }\n"
        "class B:R { get()=>2 }\n"
        "fn use(r:R):i32=>r.get()\n"
        "print(use(true?A():B()))\n",
        b"1\n", "JX0000", 5, 20,
        "JX backend: expected matching struct type; distinct declarations cannot share a layout"),
}


def success(proc, expected=b""):
    check(proc.returncode == 0 and proc.stdout == expected and not proc.stderr,
          f"expected {expected!r}, got {proc.returncode}, {proc.stdout[:100]!r}, {proc.stderr[:256]!r}")


def diagnostic(proc, mode, phase, code, line, columns, stdout=b""):
    check(proc.returncode == 1 and proc.stdout == stdout and len(proc.stderr.splitlines()) == 1,
          f"expected one {mode} {phase} diagnostic, got {proc.returncode}, {proc.stderr[:256]!r}")
    data = json.loads(proc.stderr)
    required = dict(mode=mode, phase=phase, code=code, source="main.jx", line=line)
    check(isinstance(data, dict) and required.items() <= data.items()
          and type(data.get("line")) is int and type(data.get("column")) is int
          and data.get("column") in columns and isinstance(data.get("message"), str)
          and data["message"], f"unexpected {mode} diagnostic: {data}")
    return data


def compile_case(jx, cwd, mode):
    exe = cwd / mode
    before = set(cwd.iterdir())
    result, _ = run([jx, JSON, "build", "main.jx", BACKENDS[mode], "-o", exe.name],
                    cwd, isolated=mode == "jx-aot")
    if result.returncode:
        check(not exe.exists() and not exe.is_symlink(),
              f"{mode} left an output after rejecting the input")
        check(set(cwd.iterdir()) == before, f"{mode} rejection changed the output directory")
    else:
        success(result)
        check(exe.is_file() and check_elf(exe), f"missing or unexpected {mode} ELF")
    return result, exe


def compare_program(jx, cwd, expected, rejection, *, include_rust=True):
    vm, _ = run([jx, JSON, "run", "main.jx"], cwd)
    success(vm, expected)
    if include_rust:
        result, exe = compile_case(jx, cwd, "rust-aot")
        check(result.returncode == 0, f"unexpected rejection: {result.stderr[:256]!r}")
        output, _ = run([exe], cwd)
        success(output, expected)
    result, exe = compile_case(jx, cwd, "jx-aot")
    if result.returncode:
        check(include_rust, f"unexpected rejection: {result.stderr[:256]!r}")
        code, line, column, message = rejection
        data = diagnostic(result, "jx-aot", "compile", code, line, (column,))
        check(data["message"] == message, f"unexpected rejection: {data}")
        return dict(status="rust-only", diagnostic=data)
    output, _ = run([exe], cwd)
    success(output, expected)
    return dict(status="match")


def strict_case(jx, cwd, name):
    text, expected, *rejection = STRICT_CASES[name]
    (cwd / "main.jx").write_text(text, encoding="utf-8")
    result = compare_program(jx, cwd, expected, rejection)
    return dict(name=name, expected=expected.decode(), **result)


def width_case(jx, cwd, count, *, defaults=False, include_rust=True):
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
    result = compare_program(jx, cwd, b"42\n", ("JX0000", 2, 7, LIMIT_MESSAGE),
                             include_rust=include_rust)
    return dict(parameters=count, defaults=defaults, slots=slots, **result)


def inferred_array(jx, cwd):
    # The unannotated VM array keeps the assigned i32. A fixed-layout AOT
    # must reject this write instead of silently changing the shift width.
    (cwd / "main.jx").write_text("const xs=[i64(1)]\n" + ARRAY_WRITE, encoding="utf-8")
    vm, _ = run([jx, JSON, "run", "main.jx"], cwd)
    success(vm, b"2147483647\n")
    rows = {}
    for mode, message in (("rust-aot", "strict AOT expected I64, got I32"),
                          ("jx-aot", "JX backend: expected i64, got i32")):
        result, _ = compile_case(jx, cwd, mode)
        data = diagnostic(result, mode, "compile", "JX2005", 2, (7,))
        check(data["message"] == message, f"unexpected rejection: {data}")
        rows[mode] = {k: data[k] for k in ("code", "line", "column", "message")}
    return rows


def compile_errors(jx, cwd):
    # The Rust lowerer currently points at the operator or call, the JX
    # lowerer at the operand. Keep both coordinates visible in the report.
    cases = [
        ("name", "print(missing)", "JX2003", 1, (7,)),
        ("syntax", "print(1", "JX2004", 1, (8,)),
        ("operand", "fn f(x:i32):i32 {return x + true}\nprint(f(1))", "JX2005", 1, (27, 29)),
        ("argument", "fn f(x:i32):i32 => x\nprint(f(true))", "JX2005", 2, (7, 9)),
    ]
    rows = {"inferred_i64_array": inferred_array(jx, cwd)}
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
    report = {"cli_sha256": fingerprint, "width": {}, "strict": []}
    with tempfile.TemporaryDirectory() as tmp:
        report["compile_errors"] = compile_errors(jx, Path(tmp))
        report["runtime_error"] = runtime_error(jx, Path(tmp))
    for name in STRICT_CASES:
        with tempfile.TemporaryDirectory() as tmp:
            report["strict"].append(strict_case(jx, Path(tmp), name))
    for name, (include_rust, cases) in WIDTH_GROUPS.items():
        rows = []
        for count, defaults in cases:
            with tempfile.TemporaryDirectory() as tmp:
                rows.append(width_case(jx, Path(tmp), count, defaults=defaults,
                                       include_rust=include_rust))
        report["width"][name] = rows
    check(digest(jx.read_bytes()) == fingerprint, "CLI changed during probe")
    report["counts"] = {
        name: dict(Counter(row["status"] for row in rows))
        for name, rows in {**report["width"], "strict": report["strict"]}.items()
    }
    return report


def exit_code(report):
    return 2 if any(group.get("rust-only", 0) for group in report["counts"].values()) else 0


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
    return exit_code(report)


if __name__ == "__main__":
    raise SystemExit(main())
