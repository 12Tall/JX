"""Check Linux x86-64 runtime boundaries on a local musl build of JX."""
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from backend_probe import check_elf, run
from benchmark import EXAMPLES, JX


OUTPUT = b"1024 7 7 7\n"
FILE_PROGRAM = """\
import {readText} from "std.fs"
fn show(path:string):i32 {
    const data, err = readText(path, 4096)
    if err != null { print(err); return 0 }
    print(data.length)
    return 1
}
show("input.txt")
show("absent.txt")
"""
FILE_OUTPUT = b"3\nNotFound\n"
# Excludes the initial execve performed by the tracer.
ELF_CALLS = {"mmap", "mremap", "munmap", "write", "clock_gettime",
             "clone", "sched_getaffinity", "futex", "exit"}
FILE_ELF_CALLS = {"openat", "fstat", "mmap", "read", "close", "munmap", "write", "exit"}
REQUIRED = {
    "jx-run": ELF_CALLS,
    "jx-build": {"read", "write", "fsync"},
    "jit": {"read", "write", "mmap", "mprotect", "munmap"},
    "vm": {"read", "write"},
    "rust-run": {"write"},
    "file-vm": {"read", "write", "close"},
    "file-jx-run": FILE_ELF_CALLS,
    "file-rust-run": {"read", "write", "close"},
}


def _records(trace):
    for line in trace.splitlines():
        match = re.fullmatch(r"(\w+)\((.*)\)\s+= (0x[0-9a-f]+|-?\d+|\?)"
                             r"(?: ([A-Z][A-Z0-9_]*))?(?: .*)?", line)
        if not match:
            raise ValueError(f"unrecognized strace record: {line[:80]}")
        yield match.groups()


def records(trace):
    for name, args, result, _ in _records(trace):
        yield name, args, result


def check_file_trace(trace, standalone):
    """Follow the fixture's descriptor, not unrelated source and startup I/O."""
    fd = mapping = None
    total = 0
    events = []
    for name, args, result, errno in _records(trace):
        first = args.split(",", 1)[0]
        if name in {"open", "openat"}:
            path = re.fullmatch(r'(?:AT_FDCWD, )?"(input|absent)\.txt", O_RDONLY'
                                r'(?:\|O_(?:CLOEXEC|NONBLOCK|LARGEFILE))*', args)
            if standalone and (not path or not args.startswith("AT_FDCWD, ") or
                               args.split(", ")[-1] != "O_RDONLY|O_NONBLOCK|O_CLOEXEC"):
                raise ValueError("unexpected file access")
            if not path:
                continue
            if path[1] == "input" and result.isdecimal() and int(result) >= 3:
                fd = result
                events.append("open")
            elif path[1] == "absent" and result == "-1" and errno == "ENOENT":
                events.append("missing")
            else:
                raise ValueError("unexpected file open result")
        elif standalone and name == "fstat":
            if first != fd or result != "0":
                raise ValueError("unexpected metadata check")
            events.append("stat")
        elif standalone and name == "mmap" and args.startswith("NULL, 4097, "):
            if not result.startswith("0x") or args != (
                    "NULL, 4097, PROT_READ|PROT_WRITE, MAP_PRIVATE|MAP_ANONYMOUS, -1, 0"):
                raise ValueError("invalid read buffer")
            mapping = result
            events.append("map")
        elif name in {"read", "close"} and (standalone or first == fd):
            if first != fd or not result.isdecimal():
                raise ValueError("unexpected read or close")
            if name == "close":
                if total != 3 or result != "0":
                    raise ValueError("incomplete file read")
                fd = None
                events.append("close")
            else:
                if standalone:
                    if mapping is None or "eof" in events:
                        raise ValueError("read outside buffer lifetime")
                    # A zero-byte request can return zero before EOF. Each
                    # read must fit the remaining limit+1 byte mapping.
                    count = int(args.rsplit(", ", 1)[-1])
                    if not 0 < count <= 4097 - total or int(result) > count:
                        raise ValueError("invalid file read extent")
                    if result == "0":
                        events.append("eof")
                total += int(result)
        elif standalone and name == "munmap" and first == mapping:
            if args != f"{mapping}, 4097" or result != "0":
                raise ValueError("invalid read buffer release")
            mapping = None
            events.append("unmap")
    expected = (["open", "stat", "map", "eof", "close", "unmap", "missing"]
                if standalone else ["open", "close", "missing"])
    if events != expected:
        raise ValueError("incomplete file or buffer lifetime")


def check_trace(phase, traces):
    """Read independent strace -ff logs. Never infer ordering across threads."""
    # Apply the same dependency and publication rules to both CLI spellings.
    phase = {"default-build": "jx-build", "default-run": "jx-run"}.get(phase, phase)
    counts = Counter()
    successful = set()
    source = reclaimed = False
    workers = 0
    for trace in traces:
        if phase.startswith("file-"):
            check_file_trace(trace, phase == "file-jx-run")
        writable = set()
        executable = set()
        for index, (name, args, result) in enumerate(records(trace)):
            counts[name] += 1
            if name == "execveat" or (name == "execve" and index != 0):
                raise ValueError("unexpected external program")
            if phase in {"jx-run", "file-jx-run"}:
                if name not in REQUIRED[phase] and name != "execve":
                    raise ValueError(f"unexpected independent ELF syscall: {name}")
                if name == "write" and not args.startswith(("1,", "2,")):
                    raise ValueError("unexpected output descriptor")
                if name == "clock_gettime" and not args.startswith("CLOCK_MONOTONIC,"):
                    raise ValueError("expected monotonic clock")
            if name in {"mmap", "mprotect"} and "PROT_EXEC" in args and "PROT_WRITE" in args:
                raise ValueError("writable executable mapping")
            if result.startswith("-") or (result == "?" and name not in {"exit", "exit_group"}):
                continue
            successful.add(name)
            if name in {"clone", "clone3"}:
                if "CLONE_THREAD" not in args:
                    raise ValueError("unexpected process instead of worker thread")
                workers += 1
            if name in {"open", "openat"} and re.search(r'["/]main\.jx", O_RDONLY', args):
                source = True
            if phase == "jit" and name in {"mmap", "mprotect", "munmap"}:
                addr, size, *rest = args.split(", ")
                if name == "mmap" and rest[0] == "PROT_READ|PROT_WRITE":
                    writable.add((result, size))
                elif name == "mprotect" and "PROT_EXEC" in args:
                    if (addr, size) not in writable or rest[0] != "PROT_READ|PROT_EXEC":
                        raise ValueError("unexpected JIT code mapping")
                    writable.remove((addr, size))
                    executable.add((addr, size))
                elif name == "munmap":
                    writable.discard((addr, size))
                    if (addr, size) in executable:
                        executable.remove((addr, size))
                        reclaimed = True
        if executable:
            raise ValueError("unreleased JIT mapping")
    missing = (REQUIRED[phase] | {"execve"}) - successful
    if missing or counts["execve"] != 1:
        raise ValueError(f"missing successes {sorted(missing)}, execve count {counts['execve']}")
    if phase in {"vm", "rust-run", "jx-run"} and not workers:
        raise ValueError("no worker thread created")
    if phase == "jx-run" and counts["exit"] != workers + 1:
        raise ValueError("incomplete worker trace")
    if phase in {"vm", "jit", "jx-build", "file-vm"} and not source:
        raise ValueError("no source file opened")
    if phase == "jx-build" and not (successful & {"link", "linkat"} and
                                    successful & {"unlink", "unlinkat"}):
        raise ValueError("missing file publication or temporary cleanup")
    if phase == "jit" and not reclaimed:
        raise ValueError("no complete JIT mapping lifetime")
    return dict(sorted(counts.items()))


def trace(phase, command, cwd, expected):
    tracer = shutil.which("strace")
    if not tracer:
        raise ValueError("strace required")
    with tempfile.TemporaryDirectory() as tmp:
        prefix = Path(tmp) / "calls"
        # Keep the trace files outside the application directory. A separate file
        # per task avoids interleaving unfinished/resumed syscall records.
        proc, _ = run([tracer, "-ff", "-qq", "-s", "256", "-o", prefix, *command], cwd)
        if proc.returncode or proc.stdout != expected:
            raise ValueError(f"{phase}: exit {proc.returncode}, {proc.stderr[:256]!r}, "
                             f"stdout {proc.stdout[:128]!r}")
        if phase == "jit":
            if not re.fullmatch(rb"jit: compiled=[1-9]\d* calls=[1-9]\d*\n", proc.stderr):
                raise ValueError(f"JIT did not run: {proc.stderr[:256]!r}")
        elif proc.stderr:
            raise ValueError(f"{phase}: {proc.stderr[:256]!r}")
        logs = [path.read_text() for path in Path(tmp).glob("calls.*")]
        try:
            calls = check_trace(phase, logs)
        except ValueError as error:
            raise ValueError(f"{phase}: {error}") from error
        # Report categories only, without raw paths, argument data or addresses.
        files = sorted({root for root in ("/proc/", "/sys/") for log in logs
                        if re.search(r'^open(?:at)?\([^"]*"' + root, log, re.M)})
        return {"calls": calls, "system_file_attempts": files}


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def probe_files(jx, cwd, report):
    source = cwd / "main.jx"
    source.write_text(FILE_PROGRAM, encoding="utf-8")
    report["file_source_sha256"] = digest(source)
    # Compile before the input exists, then remove the source before AOT runs.
    for name, flags in (("file-jx-run", []), ("file-rust-run", ["--backend=rust"])):
        proc, _ = run([jx, "build", source.name, *flags, "-o", name], cwd, isolated=not flags)
        if proc.returncode or proc.stdout or proc.stderr or not check_elf(cwd / name):
            raise ValueError(f"{name}: expected successful static build")
    (cwd / "input.txt").write_bytes(b"JX\n")
    report["file-vm"] = trace("file-vm", [jx, "run", source.name], cwd, FILE_OUTPUT)
    source.unlink()
    for phase in ("file-jx-run", "file-rust-run"):
        exe = cwd / phase
        report[phase] = trace(phase, [exe], cwd, FILE_OUTPUT)
        report[phase]["sha256"] = digest(exe)


def probe(jx, cwd):
    if not check_elf(jx):
        raise ValueError("use the static musl CLI")
    source = cwd / "main.jx"
    report = {"cli_sha256": digest(jx)}
    shutil.copyfile(EXAMPLES / "recursion.jx", source)
    report["jit"] = trace("jit", [jx, "run", source.name, "--jit", "--jit-stats"],
                          cwd, b"144\n89\n")
    shutil.copyfile(EXAMPLES / "runtime.jx", source)
    report["source_sha256"] = digest(source)
    report["vm"] = trace("vm", [jx, "run", source.name], cwd, OUTPUT)
    build = [jx, "build", source.name]
    report["default-build"] = trace("default-build", [*build, "-o", "default"], cwd, b"")
    report["jx-build"] = trace("jx-build", [*build, "--backend=jx", "-o", "app"], cwd, b"")
    if digest(cwd / "default") != digest(cwd / "app"):
        raise ValueError("default build differs from --backend=jx")
    rust = [*build, "--backend=rust", "-o", "reference"]
    refused, _ = run(rust, cwd)
    if (refused.returncode != 1 or refused.stdout or b"cannot launch rustc" not in refused.stderr
            or (cwd / "reference").exists()):
        raise ValueError("expected clean strict Rust build rejection without rustc")
    report["rust-build"] = {"without_rustc": "rejected"}
    compiled, _ = run(rust, cwd, isolated=False)
    if compiled.returncode or compiled.stdout or compiled.stderr:
        raise ValueError(f"strict Rust build failed: {compiled.stderr[:256]!r}")
    source.unlink()
    for phase, name in (("default-run", "default"), ("jx-run", "app"), ("rust-run", "reference")):
        exe = cwd / name
        if not check_elf(exe):
            raise ValueError(f"{phase}: unexpected ELF headers")
        report[phase] = trace(phase, [exe], cwd, OUTPUT)
        report[phase]["sha256"] = digest(exe)
    probe_files(jx, cwd, report)
    if digest(jx) != report["cli_sha256"]:
        raise ValueError("CLI changed during probe")
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jx", type=Path, default=JX)
    parser.add_argument("--out", type=Path, required=True, help="new JSON report")
    args = parser.parse_args()
    try:
        with tempfile.TemporaryDirectory() as tmp:
            report = probe(args.jx.resolve(strict=True), Path(tmp))
        with args.out.open("x", encoding="utf-8") as out:
            json.dump(report, out, indent=2)
            out.write("\n")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"runtime probe failed: {error}\n")
    print("matched VM, JIT, default and explicit JX builds, independent ELFs and Rust AOT")


if __name__ == "__main__":
    main()
