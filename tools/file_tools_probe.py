"""Check Linux file-tool retries, byte offsets and cleanup with strace."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

from backend_probe import run
from runtime_probe import digest, records


PROGRAM = """\
import {readStdin} from "std.io"
import {writeTextNew} from "std.fs"
const text, readError = readStdin(32)
if readError != null {
    print(readError)
} else {
    const count, writeError = writeTextNew("result", text)
    if writeError == null { print(count) } else { print(writeError) }
}
"""
DATA = "x甲🙂\n".encode()
COUNT = f"{len(DATA)}\n".encode()
TRACE = "openat,read,write,close,renameat2,unlinkat"


def invoke(command, cwd, inject=None, occupied=False):
    target = cwd / "result"
    if occupied:
        target.write_bytes(b"original")
    trace = cwd / "syscalls"
    args = ["strace", "-qq", "-o", trace, "-e", f"trace={TRACE}"]
    if inject:
        args.extend(["-e", f"inject={inject}"])
    result = subprocess.run([*args, *command], cwd=cwd, input=DATA,
                            capture_output=True, timeout=15)
    if result.returncode or result.stderr:
        raise ValueError(f"execution failed ({inject}): {result.stderr[:200]!r}")
    logged = trace.read_text()
    if logged.count("(INJECTED)") != int(bool(inject)):
        raise ValueError(f"incorrect injection count ({inject})")
    return result.stdout, list(records(logged))


def operation(calls, name, prefix):
    for i, (op, args, _) in enumerate(calls):
        if op == name and args.startswith(prefix):
            return i
    raise ValueError(f"missing {name}({prefix}...)")


def publication(calls):
    created = [(i, args, fd) for i, (op, args, fd) in enumerate(calls)
               if op == "openat" and "O_EXCL" in args and "O_CREAT" in args]
    if len(created) != 1:
        raise ValueError("expected one exclusive temporary")
    opened, args, temp = created[0]
    directory, filename, _ = args.split(", ", 2)
    if temp == directory or not all(fd.isdecimal() and int(fd) > 2 for fd in (directory, temp)):
        raise ValueError("expected temporary relative to an open parent directory")
    # Ignore closes during loader startup or VM source loading, even if
    # their descriptor number is subsequently reused by the temporary.
    start = opened + operation(calls[opened:], "write", f"{temp},")
    closes = [(i, args) for i, (op, args, _) in enumerate(calls)
              if i > opened and op == "close" and args in (directory, temp)]
    if [fd for _, fd in closes] != [temp, directory] or closes[0][0] <= start:
        raise ValueError("expected one close per descriptor, temporary before parent")
    close, parent = (i for i, _ in closes)
    publish = f'{directory}, {filename}, {directory}, "result", RENAME_NOREPLACE'
    for i, (op, args, _) in enumerate(calls):
        if op == "renameat2" and (args != publish or not close < i < parent):
            raise ValueError("publication used unexpected descriptors, names or close order")
    return start, close, parent


def probe(command, root):
    # Calibrate each injection against this executable's own successful run.
    base = root / "base"
    base.mkdir()
    stdout, calls = invoke(command, base)
    if stdout != COUNT or (base / "result").read_bytes() != DATA:
        raise ValueError("incorrect baseline result")
    read = operation(calls, "read", "0,")
    eof = operation(calls[read + 1:], "read", "0,") + read + 1
    write, close, parent = publication(calls)
    rename = operation(calls, "renameat2", "")
    if (not read < eof < write < close < rename < parent or calls[read][2] != str(len(DATA))
            or any(calls[i][2] != "0" for i in (eof, close, rename, parent))):
        raise ValueError("invalid read to EOF, close or publication order")

    # strace simulates a successful short write without writing its bytes.
    # The file must contain exactly the remaining suffix, with no duplication.
    cases = [
        ("read_retry", read, "error=EINTR", COUNT, DATA),
        ("read_again", read, "error=EAGAIN", b"WouldBlock\n", None),
        ("read_after_short", eof, "error=EIO", b"IoError\n", None),
        ("write_retry", write, "error=EINTR", COUNT, DATA),
        ("write_short", write, "retval=2", COUNT, DATA[2:]),
        ("write_zero", write, "retval=0", b"IoError\n", None),
        ("write_fail", write, "error=EIO", b"IoError\n", None),
        ("close_fail", close, "error=EIO", b"IoError\n", None),
        ("close_interrupt", close, "error=EINTR", b"IoError\n", None),
        ("rename_retry", rename, "error=EINTR", COUNT, DATA),
        ("rename_denied", rename, "error=EACCES", b"PermissionDenied\n", None),
        ("parent_close_fail", parent, "error=EIO", b"IoError\n", DATA),
        ("cleanup_retry", None, "error=EINTR", b"AlreadyExists\n", b"original"),
        ("cleanup_fail", None, "error=EIO", b"AlreadyExists\n", b"original"),
    ]
    for label, index, fault, message, expected in cases:
        cwd = root / label
        cwd.mkdir()
        op, occurrence = "unlinkat", 1
        if index is not None:
            op = calls[index][0]
            occurrence = sum(n == op for n, _, _ in calls[:index + 1])
        failed_cleanup = label == "cleanup_fail"
        out, events = invoke(command, cwd, f"{op}:{fault}:when={occurrence}", index is None)
        target = cwd / "result"
        actual = target.read_bytes() if target.exists() else None
        if out != message or actual != expected:
            raise ValueError(f"{root.name}/{label}: unexpected result {out!r}, {actual!r}")
        if op != "read" or label == "read_retry":
            _, file_close, parent_close = publication(events)
            if label == "parent_close_fail":
                published = operation(events, "renameat2", "")
                if (events[file_close][2], events[published][2], events[parent_close][2]) != (
                        "0", "0", "-1"):
                    raise ValueError("expected parent close failure after successful publication")
        extra = set(cwd.iterdir()) - {target, cwd / "syscalls"}
        if len(extra) != int(failed_cleanup) or any(f.read_bytes() != DATA for f in extra):
            raise ValueError(f"{label}: incorrect temporary cleanup")
    return [case[0] for case in cases]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jx", type=Path, required=True)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    try:
        if not shutil.which("strace"):
            raise ValueError("strace required")
        jx = args.jx.resolve(strict=True)
        summary = {"cli_sha256": digest(jx), "backends": {}}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            script = root / "main.jx"
            script.write_text(PROGRAM)
            for name in ("vm", "jx", "rust"):
                command = [jx, "run", script]
                if name != "vm":
                    binary = root / f"app-{name}"
                    built, _ = run([jx, "build", script, f"--backend={name}", "-o", binary],
                                   root, isolated=name == "jx")
                    if built.returncode or built.stdout or built.stderr:
                        raise ValueError(f"{name} build failed: {built.stderr[:200]!r}")
                    command = [binary]
                cwd = root / name
                cwd.mkdir()
                summary["backends"][name] = probe(command, cwd)
        if args.out:
            with args.out.open("x", encoding="utf-8") as out:
                json.dump(summary, out, indent=2)
                out.write("\n")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"file tools probe failed: {error}\n")
    print("verified retries, short transfers, failed closes and cleanup on VM, JX and Rust")


if __name__ == "__main__":
    main()
