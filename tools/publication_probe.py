"""Replay Linux x86-64 JX host publication, including interrupted and failed fsync."""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from backend_probe import check_elf, run
from runtime_probe import digest, records


CASES = ("success", "EINTR", "EIO", "existing")


def check_trace(case, trace):
    calls = list(records(trace))
    injected = case in ("EINTR", "EIO")
    syncs = 2 if case == "EINTR" else 1
    # Source loading can reuse the same descriptor as the output. Only
    # ignore complete open/close pairs before the temporary file is created.
    start = 0
    while (start + 1 < len(calls) and calls[start][0] in ("open", "openat")
           and ".jx-elf-" not in calls[start][1]
           and calls[start + 1] == ("close", calls[start][2], "0")):
        start += 2
    calls = calls[start:]
    lines = trace.splitlines()[start:]
    if case not in CASES or len(calls) != syncs + 3 + (case != "EIO"):
        raise ValueError(f"{case}: unexpected publication sequence")
    name, args, fd = calls[0]
    if name == "openat" and args.startswith("AT_FDCWD, "):
        args = args.removeprefix("AT_FDCWD, ")
    elif name != "open":
        raise ValueError(f"{case}: expected temporary file creation")
    created = re.fullmatch(r'("\.jx-elf-\d+"), O_WRONLY\|O_CREAT\|O_EXCL'
                           r'(?:\|O_LARGEFILE)?\|O_CLOEXEC, 0755', args)
    if not created or calls[syncs + 1] != ("close", fd, "0"):
        raise ValueError(f"{case}: incorrect temporary file lifetime")
    if not fd.isdecimal() or int(fd) < 3 or trace.count("(INJECTED)") != int(injected):
        raise ValueError(f"{case}: unexpected descriptor or injection count")
    if injected and not re.search(rf"= -1 {case}\b.*\(INJECTED\)", lines[1]):
        raise ValueError(f"{case}: wrong fsync failure")
    for index in range(syncs):
        result = "-1" if injected and index == 0 else "0"
        if calls[index + 1] != ("fsync", fd, result):
            raise ValueError(f"{case}: unexpected fsync result or retry")

    # The same temporary name must be linked and cleaned up in that order.
    temp = created[1]
    if calls[-1] not in (("unlink", temp, "0"), ("unlinkat", f"AT_FDCWD, {temp}, 0", "0")):
        raise ValueError(f"{case}: missing temporary cleanup")
    if case != "EIO":
        name, args, result = calls[-2]
        if (name, args) not in (("link", f'{temp}, "app"'),
                               ("linkat", f'AT_FDCWD, {temp}, AT_FDCWD, "app", 0')):
            raise ValueError(f"{case}: unexpected publication target")
        if case == "existing":
            if result != "-1" or "= -1 EEXIST " not in lines[-2]:
                raise ValueError("expected existing target rejection")
        elif result != "0":
            raise ValueError(f"{case}: link failed")
    return syncs


def probe_case(jx, tracer, case, cwd):
    source = cwd / "main.jx"
    source.write_text("print(42)\n", encoding="utf-8")
    app = cwd / "app"
    if case == "existing":
        app.write_bytes(b"preserved")
    command = [tracer, "-qq", "-o", "calls", "-e",
               "trace=open,openat,fsync,close,link,linkat,unlink,unlinkat"]
    if case in ("EINTR", "EIO"):
        command.extend(["-e", f"inject=fsync:error={case}:when=1"])
    proc, _ = run([*command, jx, "build", "main.jx", "-o", "app"], cwd)
    syncs = check_trace(case, (cwd / "calls").read_text())
    error = {"EIO": b"(os error 5)", "existing": b"(os error 17)"}.get(case)
    if proc.returncode != int(bool(error)) or proc.stdout or list(cwd.glob(".jx-elf-*")):
        raise ValueError(f"{case}: unexpected exit, output or temporary file")
    summary = {"exit": proc.returncode, "fsync": syncs}
    if error:
        if not proc.stderr.startswith(b"app: ") or error not in proc.stderr:
            raise ValueError(f"{case}: incorrect publication diagnostic")
        if case == "EIO" and app.exists() or case == "existing" and app.read_bytes() != b"preserved":
            raise ValueError(f"{case}: output changed")
        summary["error"] = "EIO" if case == "EIO" else "EEXIST"
    else:
        if proc.stderr or not check_elf(app):
            raise ValueError(f"{case}: expected a static executable")
        source.unlink()
        out, _ = run([app], cwd)
        if (out.returncode, out.stdout, out.stderr) != (0, b"42\n", b""):
            raise ValueError(f"{case}: unexpected executable behavior")
        summary["sha256"] = digest(app)
    return summary


def probe(jx):
    tracer = shutil.which("strace")
    if not tracer or not check_elf(jx):
        raise ValueError("strace and a static musl CLI are required")
    report = {"cli_sha256": digest(jx), "cases": {}}
    for case in CASES:
        with tempfile.TemporaryDirectory() as directory:
            report["cases"][case] = probe_case(jx, tracer, case, Path(directory))
    if report["cases"]["success"]["sha256"] != report["cases"]["EINTR"]["sha256"]:
        raise ValueError("retry changed executable bytes")
    if digest(jx) != report["cli_sha256"]:
        raise ValueError("CLI changed during probe")
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jx", type=Path, required=True)
    parser.add_argument("--before", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    try:
        report = {"current": probe(args.jx.resolve(strict=True))}
        if args.before:
            report["before"] = probe(args.before.resolve(strict=True))
            if report["before"]["cases"] != report["current"]["cases"]:
                raise ValueError("publication behavior differs from baseline")
        with args.out.open("x", encoding="utf-8") as out:
            json.dump(report, out, indent=2)
            out.write("\n")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f"publication probe failed: {error}\n")
    print("verified publication, interrupted sync, failed sync and existing output")


if __name__ == "__main__":
    main()
