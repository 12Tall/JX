"""Measure jx-lsp edit-to-diagnostics latency and check incremental results.

Each edit is timed from didChange to the matching publishDiagnostics. With
--compare, a fresh server opens the same text after every edit and its
diagnostics must be identical: caching may change speed, never results.
--replay opens a file and sends the given texts as its next versions, each
compared with a fresh server, and prints every version's diagnostics.

    python3 -B tools/lsp_latency.py --jx target/x86_64-unknown-linux-musl/release/jx \
        --rounds 20 --compare compiler examples synthetic
    python3 -B tools/lsp_latency.py --jx JX --replay main.jx v2.txt v3.txt
"""
import argparse
import json
import re
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class Server:
    def __init__(self, jx, cwd):
        self.proc = subprocess.Popen([jx, "lsp"], cwd=cwd, stdin=subprocess.PIPE,
                                     stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.next_id = 0
        self.request("initialize", dict(capabilities={}))
        self.send("initialized")

    def write(self, msg):
        data = json.dumps(msg, ensure_ascii=False).encode()
        self.proc.stdin.write(b"Content-Length: %d\r\n\r\n" % len(data) + data)
        self.proc.stdin.flush()

    def send(self, method, params=None):
        self.write(dict(jsonrpc="2.0", method=method, params=params or {}))

    def read(self):
        size = None
        while True:
            line = self.proc.stdout.readline()
            if not line:
                raise EOFError("jx-lsp exited")
            if line in (b"\r\n", b"\n"):
                break
            if line.lower().startswith(b"content-length:"):
                size = int(line.split(b":")[1])
        return json.loads(self.proc.stdout.read(size))

    def request(self, method, params=None):
        self.next_id += 1
        self.write(dict(jsonrpc="2.0", id=self.next_id, method=method, params=params or {}))
        while True:
            msg = self.read()
            if msg.get("id") == self.next_id:
                return msg

    def diagnostics(self, uri, version, limit=60):
        """Wait for this document's diagnostics at this version."""
        def expired(*_):
            raise TimeoutError(f"no diagnostics for {uri} version {version} within {limit}s")
        signal.signal(signal.SIGALRM, expired)
        signal.alarm(limit)
        try:
            while True:
                msg = self.read()
                params = msg.get("params", {})
                if (msg.get("method") == "textDocument/publishDiagnostics"
                        and params.get("uri") == uri and params.get("version") == version):
                    return params["diagnostics"]
        finally:
            signal.alarm(0)

    def open(self, path, text, version=1):
        uri = path.as_uri()
        self.send("textDocument/didOpen", dict(textDocument=dict(
            uri=uri, languageId="jx", version=version, text=text)))
        return uri

    def change(self, uri, version, text):
        self.send("textDocument/didChange", dict(
            textDocument=dict(uri=uri, version=version), contentChanges=[dict(text=text)]))

    def close(self):
        try:
            self.request("shutdown")
            self.send("exit")
            self.proc.wait(timeout=5)
        except (EOFError, BrokenPipeError, subprocess.TimeoutExpired):
            self.proc.kill()


def cold(jx, cwd, path, text):
    """Diagnostics from a fresh server, the reference for every edit."""
    server = Server(jx, cwd)
    try:
        uri = server.open(path, text)
        return server.diagnostics(uri, 1)
    finally:
        server.close()


FUNCTION = re.compile(r"^(\s*)(export\s+)?(fn|function)\s+\w+\s*\([^)]*\)\s*(:\s*[^{=]+)?\{\s*$")


def body_edit(text, n):
    """Add a local constant at the start of the last block-bodied function."""
    lines = text.split("\n")
    for i in range(len(lines) - 1, -1, -1):
        match = FUNCTION.match(lines[i])
        if match:
            lines.insert(i + 1, f"{match.group(1)}    const probe_{n} = {n}")
            return "\n".join(lines)
    return None


EDITS = {
    "comment": lambda text, n: f"{text}\n// probe {n}\n",
    "body": body_edit,
    "function": lambda text, n: f"{text}\nfn probe_{n}(box) {{ box.n = {n} }}\n",
}


def percentile(values, p):
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, round(p / 100 * (len(ordered) - 1)))]


def measure(jx, cwd, path, rounds, compare, report, label, dependency=None, effect=None):
    """Time edits of `path`; with `dependency`, edits there re-check `path`."""
    server = Server(jx, cwd)
    text = path.read_text()
    start = time.perf_counter()
    uri = server.open(path, text)
    first = server.diagnostics(uri, 1)
    report.append(dict(label=label, edit="open", times=[(time.perf_counter() - start) * 1000],
                       mismatches=0, diagnostics=len(first)))
    kinds = dict(EDITS)
    if effect:
        kinds["effect"] = effect
    version = 1
    for kind, make in kinds.items():
        times, mismatches = [], 0
        for n in range(rounds):
            edited = make(text, n)
            if edited is None:
                break
            version += 1
            start = time.perf_counter()
            server.change(uri, version, edited)
            got = server.diagnostics(uri, version)
            times.append((time.perf_counter() - start) * 1000)
            if compare and got != cold(jx, cwd, path, edited):
                mismatches += 1
            # Return to the original text so every edit starts from the same state.
            version += 1
            server.change(uri, version, text)
            server.diagnostics(uri, version)
        if times:
            report.append(dict(label=label, edit=kind, times=times, mismatches=mismatches))
    if dependency:
        # An unopened dependency changes on disk and gains a real cycle: a stale
        # cache would keep the old module and miss the new diagnostic.
        dep_text = dependency.read_text()
        times, mismatches, seen = [], 0, 0
        for n in range(rounds):
            dependency.write_text(f"{dep_text}\nconst probe_loop = {{}}\nprobe_loop.self = probe_loop\n")
            try:
                edited = f"{text}\n// probe {n}\n"
                version += 1
                start = time.perf_counter()
                server.change(uri, version, edited)
                got = server.diagnostics(uri, version)
                times.append((time.perf_counter() - start) * 1000)
                seen += bool(got)
                if compare and got != cold(jx, cwd, path, edited):
                    mismatches += 1
            finally:
                dependency.write_text(dep_text)
            version += 1
            server.change(uri, version, text)
            server.diagnostics(uri, version)
        # The cycle must actually be reported, or the comparison proves nothing.
        mismatches += rounds - seen
        report.append(dict(label=label, edit="disk", times=times, mismatches=mismatches))
        dep_uri = server.open(dependency, dep_text)
        server.diagnostics(dep_uri, 1)
        times, mismatches, dep_version = [], 0, 1
        for n in range(rounds):
            dep_version += 1
            edited = f"{dep_text}\n// probe {n}\n"
            start = time.perf_counter()
            server.change(dep_uri, dep_version, edited)
            server.diagnostics(dep_uri, dep_version)
            got = server.diagnostics(uri, version)
            times.append((time.perf_counter() - start) * 1000)
            if compare:
                # The reference sees the edited dependency on disk.
                original = dependency.read_text()
                dependency.write_text(edited)
                try:
                    if got != cold(jx, cwd, path, text):
                        mismatches += 1
                finally:
                    dependency.write_text(original)
        report.append(dict(label=label, edit="dependency", times=times, mismatches=mismatches))
    server.close()


def replay(jx, path, versions):
    """Diagnostics for each version of `path`, and how many differ from fresh."""
    server = Server(jx, path.parent)
    mismatches, seen = 0, []
    try:
        texts = [path.read_text()] + [v.read_text() for v in versions]
        uri = server.open(path, texts[0])
        for version, text in enumerate(texts, 1):
            if version > 1:
                server.change(uri, version, text)
            got = server.diagnostics(uri, version)
            seen.append([d["message"] for d in got])
            mismatches += got != cold(jx, path.parent, path, text)
    finally:
        server.close()
    return seen, mismatches


def synthetic(root, modules):
    """A layered project: each module imports up to three earlier ones."""
    for i in range(modules):
        imports = [j for j in (i - 1, i - 2, i - 5) if j >= 0]
        lines = [f"import {{ put{j}, make{j} }} from './m{j}'" for j in imports]
        lines.append(f"export fn make{i}() {{\n    const items: i32[] = []\n    return {{ id: {i}, items }}\n}}")
        lines.append(f"export fn put{i}(box, value) {{\n    box.child = value\n    box.items.push({i})\n}}")
        for k in range(8):
            lines.append(f"fn helper{i}_{k}(a, b) {{\n    let n = 0\n    while n < {k} {{ n += 1 }}\n    a.next = b\n    return n\n}}")
        for j in imports:
            lines.append(f"fn use{i}_{j}() {{\n    const a = make{j}()\n    const b = make{i}()\n    put{j}(a, b)\n    return a\n}}")
        (root / f"m{i}.jx").write_text("\n".join(lines) + "\n")
    last = modules - 1
    entry = [f"import {{ put{last}, make{last} }} from './m{last}'",
             f"const a = make{last}()", f"const b = make{last}()", f"put{last}(a, b)",
             "fn touch(box, v) {\n    box.value = v\n}", "touch(a, 1)", "print(a.id)"]
    (root / "main.jx").write_text("\n".join(entry) + "\n")


def effect_edit(text, n):
    """Change what `touch` writes: a different field on every round."""
    return text.replace("box.value = v", f"box.value{n % 3} = v")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--jx", required=True)
    parser.add_argument("--rounds", type=int, default=20)
    parser.add_argument("--compare", action="store_true")
    parser.add_argument("--json")
    parser.add_argument("--sizes", default="10,50,200", help="synthetic project sizes")
    parser.add_argument("--replay", nargs="+", type=Path, metavar="FILE")
    parser.add_argument("workloads", nargs="*", choices=["compiler", "examples", "synthetic"])
    args = parser.parse_args()
    jx = str(Path(args.jx).resolve())
    if args.replay:
        seen, mismatches = replay(jx, args.replay[0].resolve(), args.replay[1:])
        for version, messages in enumerate(seen, 1):
            print(f"version {version}: {json.dumps(messages)}")
        print(f"mismatches: {mismatches}")
        sys.exit(1 if mismatches else 0)
    report = []
    if "compiler" in args.workloads:
        compiler = ROOT / "compiler"
        for name, dep in [("emit.jx", "link.jx"), ("x64.jx", "objects64.jx"), ("compile.jx", "emit.jx")]:
            measure(jx, compiler, compiler / name, args.rounds, args.compare, report,
                    f"compiler/{name}", dependency=compiler / dep)
    if "examples" in args.workloads:
        for main_file in [ROOT / "examples/bench/dispatch/main.jx", ROOT / "examples/modules/main.jx"]:
            if main_file.exists():
                measure(jx, main_file.parent, main_file, args.rounds, args.compare, report,
                        str(main_file.relative_to(ROOT)))
    if "synthetic" in args.workloads:
        for modules in map(int, args.sizes.split(",")):
            with tempfile.TemporaryDirectory() as folder:
                root = Path(folder)
                synthetic(root, modules)
                measure(jx, root, root / "main.jx", args.rounds, args.compare, report,
                        f"synthetic/{modules}", dependency=root / f"m{modules // 2}.jx",
                        effect=effect_edit)
    print(f"{'workload':28} {'edit':10} {'n':>3} {'median':>9} {'p95':>9} {'diff':>4}")
    failed = False
    for row in report:
        t = row["times"]
        print(f"{row['label']:28} {row['edit']:10} {len(t):3} {statistics.median(t):8.1f}ms "
              f"{percentile(t, 95):8.1f}ms {row['mismatches']:4}")
        failed |= row["mismatches"] > 0
    if args.json:
        Path(args.json).write_text(json.dumps(report, indent=1))
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
