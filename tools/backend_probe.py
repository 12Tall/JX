"""Compare the default build against explicit JX and Rust on local AOT cases."""
import argparse
from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

from benchmark import CASES, EXAMPLES, JX


ISOLATED = {"PATH": "/nonexistent"}


def run(command, cwd, *, isolated=True):
    start = time.monotonic_ns()
    result = subprocess.run(command, cwd=cwd, env=ISOLATED if isolated else None,
                            stdin=subprocess.DEVNULL, capture_output=True, timeout=60)
    return result, time.monotonic_ns() - start


def check_elf(path):
    headers = subprocess.run(["readelf", "-lWd", path], check=True, text=True,
                             capture_output=True, env={**os.environ, "LC_ALL": "C"}).stdout
    return ("GNU_STACK" in headers and "LOAD" in headers
            and not any(token in headers for token in ("NEEDED", "INTERP", "RWE")))


def probe(jx, case, cwd):
    src = EXAMPLES / case.source
    row = {"source": case.source}
    rejection = None
    for name, flags in (("rust", ["--backend=rust"]), ("jx", ["--backend=jx"]), ("default", [])):
        exe = cwd / name
        before = set(cwd.iterdir())
        compiled, build_ns = run([jx, "build", src, *flags, "-o", exe], cwd, isolated=name != "rust")
        data = row[name] = {"build_ns": build_ns, "build_status": compiled.returncode}
        if compiled.returncode != 0:
            reason = compiled.stderr.decode(errors="replace").strip()
            data["reason"] = reason[:512]
            if (name != "rust" and compiled.returncode == 1 and set(cwd.iterdir()) == before
                    and not compiled.stdout and "JX backend" in reason):
                # A coverage gap must reproduce with and without the selector.
                if name == "jx":
                    rejection = compiled.stderr
                    continue
                status = "unsupported" if compiled.stderr == rejection else "default-build-mismatch"
                return {**row, "status": status}
            return {**row, "status": f"{name}-build-failure"}
        if compiled.stdout or compiled.stderr or not exe.is_file():
            return {**row, "status": f"{name}-build-contract"}
        if rejection is not None:
            return {**row, "status": "default-build-mismatch"}
        data["bytes"] = exe.stat().st_size
        data["sha256"] = hashlib.sha256(exe.read_bytes()).hexdigest()
        if name != "rust" and not check_elf(exe):
            return {**row, "status": f"{name}-elf-failure"}
        if name == "default" and data["sha256"] != row["jx"]["sha256"]:
            return {**row, "status": "default-image-mismatch"}
        result, run_ns = run([exe], cwd)
        data.update(run_ns=run_ns, run_status=result.returncode,
                    stdout_sha256=hashlib.sha256(result.stdout).hexdigest())
        if result.returncode or result.stdout != case.expected.encode() or result.stderr:
            return {**row, "status": f"{name}-run-failure"}
    return {**row, "status": "match"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jx", type=Path, default=JX)
    parser.add_argument("--out", type=Path, required=True, help="new JSON report")
    args = parser.parse_args()
    jx = args.jx.resolve(strict=True)
    digest = hashlib.sha256(jx.read_bytes()).hexdigest()
    rows = []
    for case in CASES:
        if not case.aot:
            continue
        with tempfile.TemporaryDirectory() as tmp:
            try:
                row = probe(jx, case, Path(tmp))
            except (OSError, subprocess.SubprocessError) as error:
                row = {"source": case.source, "status": "probe-failure", "reason": str(error)[:512]}
        print(row["status"], case.source, flush=True)
        rows.append(row)
    if hashlib.sha256(jx.read_bytes()).hexdigest() != digest:
        raise SystemExit("CLI changed during probe")
    counts = Counter(row["status"] for row in rows)
    print(dict(counts))
    with args.out.open("x", encoding="utf-8") as out:
        json.dump({"cli_sha256": digest, "counts": counts, "cases": rows}, out,
                  ensure_ascii=False, indent=2)
        out.write("\n")
    # A coverage gap and a broken reference or wrong program are different failures.
    if not rows or set(counts) - {"unsupported", "match"}:
        return 1
    return 2 if counts["unsupported"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
