"""Exercise Linux x86-64 musl host service failures under strace."""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

from backend_probe import check_elf, run
from runtime_probe import digest, records


WORKERS = """import { buffer } from "std.resource"
import { slot, submit, pending, status, startScan, join, setDeadline } from "std.task"
fn report(t,q){print(status(t),pending(q));return 0}
const q=slot()
parallel all {
  setDeadline(60000)
  submit(q,buffer(1024))
  const a=startScan(q)
  const t=submit(q,buffer(1))
  errdefer report(t,q)
  const b=startScan(q)
  print(join(a),join(b))
}
"""
CALLS = ("openat,fstat,read,write,close,mmap,mprotect,munmap,clock_gettime,"
         "clone,fsync,linkat,unlinkat")
STACK = 2 * 1024 * 1024 + 4096


def check_stacks(calls, successes):
    """The parent launches both dedicated workers, then reclaims both stacks."""
    allocated = {}
    created = 0
    for name, args, result in calls:
        if name == "mmap" and args.startswith(f"NULL, {STACK}, PROT_READ|PROT_WRITE,"):
            if not result.startswith("0x") or result in allocated:
                raise ValueError("missing or overlapping worker stack")
            allocated[result] = "mapped"
        if name == "mprotect" and args.endswith(", 4096, PROT_NONE"):
            addr = args.split(",")[0]
            if addr in allocated and result == "0":
                allocated[addr] = "guarded"
        if name == "clone":
            ready = [addr for addr, state in allocated.items() if state == "guarded"]
            if len(ready) != 1 or "CLONE_THREAD" not in args:
                raise ValueError("worker started without a guarded stack")
            pointer = re.search(r"child_stack=(0x[0-9a-f]+)", args)
            base = int(ready[0], 16)
            if not pointer or not base + 4096 <= int(pointer[1], 16) < base + STACK:
                raise ValueError("clone stack outside its guarded mapping")
            allocated[ready[0]] = "attempted"
            created += int(result.isdecimal())
        if name == "munmap" and args.endswith(f", {STACK}"):
            if allocated.pop(args.split(",")[0], None) != "attempted" or result != "0":
                raise ValueError("unexpected stack release")
    if allocated or created != successes or sum(c[0] == "clone" for c in calls) != 2:
        raise ValueError("incomplete worker lifecycle")


def trace(jx, cwd, source, *, build=False, fault=None, error=None, stdout=b""):
    (cwd / "main.jx").write_text(source, encoding="utf-8")
    command = [shutil.which("strace"), "-qq", "-o", "calls", "-e", f"trace={CALLS}"]
    if fault:
        command.extend(["-e", f"inject={fault}"])
    args = ["build", "main.jx", "-o", "app"] if build else ["run", "main.jx"]
    proc, _ = run([*command, jx, *args], cwd)
    log = (cwd / "calls").read_text()
    if (proc.returncode != int(bool(error)) or proc.stdout != stdout or
            (error not in proc.stderr if error else proc.stderr) or
            log.count("(INJECTED)") != int(bool(fault))):
        raise ValueError(f"{fault}: unexpected result or injection count: {proc.stderr[:200]!r}")
    if (cwd / "app").exists() or list(cwd.glob(".jx-elf-*")):
        raise ValueError(f"{fault}: unexpected published or temporary file")
    return list(records(log))


def check_poll(calls, fault):
    """Track the private read endpoint through suspension and group exit."""
    opened = [(i, fd) for i, (op, args, fd) in enumerate(calls)
              if op in ("open", "openat") and '"/proc/self/fd/' in args and "O_NONBLOCK" in args]
    if len(opened) != 1 or not opened[0][1].isdecimal():
        raise ValueError("expected one private nonblocking descriptor")
    start, fd = opened[0]
    waits = [(i, result) for i, (op, args, result) in enumerate(calls)
             if op == "poll" and f"fd={fd}, events=POLLIN" in args]
    expected = {"EIO": ["-1"], "EINTR": ["-1", "0"], None: ["0"]}
    if [result for _, result in waits] != expected[fault]:
        raise ValueError("unexpected coroutine poll sequence")
    closed = [i for i, call in enumerate(calls) if i > start and call == ("close", fd, "0")]
    writes = [i for i, (op, args, _) in enumerate(calls) if op == "write" and args.startswith("1, ")]
    if (len(closed) != 1 or not writes or not start < writes[0] < waits[0][0] <= waits[-1][0] < closed[0]
            or (fault == "EIO" and closed[0] >= writes[-1]) or any(op == "clone" for op, _, _ in calls)):
        raise ValueError("wrong dispatch or descriptor cleanup order")
    return 1 + sum(op == "poll" for op, _, _ in calls[:waits[0][0]])


def coroutine_wait(jx, cwd, fault=None, nth=1):
    (cwd / "wait.jx").write_text(
        'fn input(){defer print("finished");print(awaitStdinByte(250));return 0}\n'
        'fn compute(){print(42);return 0}\n', encoding="utf-8")
    cmd = [shutil.which("strace"), "-qq", "-o", "calls", "-e", "trace=poll,open,openat,write,close,clone"]
    if fault:
        cmd += ["-e", f"inject=poll:error={fault}:when={nth}"]
    # Keep stdin open and empty. communicate() would instead deliver EOF.
    with subprocess.Popen([*cmd, jx, "run", "wait.jx", "--coroutines", "input", "compute"],
                          cwd=cwd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
        try:
            status = proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            raise
        out, err = proc.stdout.read(), proc.stderr.read()
    log = (cwd / "calls").read_text()
    if fault == "EIO":
        ok = status == 1 and out == b"42\nfinished\n" and b"wait.jx:1:42: coroutine poll" in err
    else:
        ok = status == 0 and out == b"42\n-2\nfinished\n" and not err
    if not ok or log.count("(INJECTED)") != int(bool(fault)):
        raise ValueError(f"unexpected coroutine result for {fault}: {out!r} {err[:200]!r}")
    return check_poll(list(records(log)), fault)


def probe(jx, cwd):
    if not shutil.which("strace") or not check_elf(jx):
        raise ValueError("requires strace and a static musl CLI")
    source = "//" + "x" * 5000 + "\nprint(42)\n"
    ok = trace(jx, cwd, source, stdout=b"42\n")
    # Resolve the allocation number from this binary's startup sequence.
    read = next(i for i, call in enumerate(ok) if call[0] == "read" and call[2] == "4096")
    growth = next(i for i, (op, args, _) in enumerate(ok)
                  if i > read and op == "mmap" and args.startswith("NULL, 8192, "))
    nth = sum(call[0] == "mmap" for call in ok[:growth + 1])
    failed = trace(jx, cwd, source, fault=f"mmap:error=ENOMEM:when={nth}", error=b"os error 12")
    first = next(addr for op, args, addr in reversed(failed[:read])
                 if op == "mmap" and args.startswith("NULL, 4096, "))
    if (("munmap", f"{first}, 4096", "0") not in failed[growth:] or
            ("close", failed[read][1].split(",")[0], "0") not in failed[growth:]):
        raise ValueError("source growth failure leaked the old buffer or descriptor")
    trace(jx, cwd, source, fault="read:error=EINTR:when=1", stdout=b"42\n")
    for fault in ("write:error=EIO:when=1", "close:error=EIO:when=2"):
        calls = trace(jx, cwd, source, build=True, fault=fault, error=b"os error 5")
        if (sum(c[0] == "close" for c in calls) != 2 or any(c[0] == "linkat" for c in calls)
                or not any(c[0] == "unlinkat" and c[2] == "0" for c in calls)):
            raise ValueError(f"{fault}: incorrect cleanup")
    trace(jx, cwd, WORKERS, fault="clock_gettime:error=EIO:when=1",
          error=b"monotonic clock unavailable")
    normal = trace(jx, cwd, WORKERS, stdout=b"completed completed\n")
    check_stacks(normal, 2)
    failed = trace(jx, cwd, WORKERS, fault="clone:error=EAGAIN:when=2",
                   error=b"cannot start worker thread", stdout=b"queued true\n")
    check_stacks(failed, 1)
    poll = coroutine_wait(jx, cwd)
    for fault in ("EINTR", "EIO"):
        coroutine_wait(jx, cwd, fault, poll)
    return {"cli_sha256": digest(jx), "source_growth_failure": "clean",
            "interrupted_read": "retried", "write_and_close_failure": "clean",
            "clock_failure": "reported", "worker_stacks_released_per_run": 2,
            "second_spawn_failure": "queued", "coroutine_poll": ["timeout", "retry", "cleanup"]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jx", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    try:
        with tempfile.TemporaryDirectory() as tmp:
            report = probe(args.jx.resolve(strict=True), Path(tmp))
        with args.out.open("x", encoding="utf-8") as out:
            json.dump(report, out, indent=2)
            out.write("\n")
    except (OSError, ValueError, StopIteration, subprocess.SubprocessError) as exc:
        parser.exit(1, f"host probe failed: {exc or 'missing source mapping or read'}\n")
    print("verified source, publication, clock, guarded worker stacks and coroutine waits")


if __name__ == "__main__":
    main()
