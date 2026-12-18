"""Replay Linux x86-64 ELF allocation failures with local strace injection."""
import argparse
from collections import Counter
from pathlib import Path
import subprocess
import tempfile

from runtime_probe import records


ARRAY = """fn fill():i32 {
    const a:f64[]=[1.5]
    const b=a
    errdefer print("failed", b.length, b[0])
    defer print("done")
    for i in 0..1024 { b.push(i + 0.125) }
    return a.length
}
print(fill())
"""

OBJECT = """fn test():i32 {
    const a:f64[]=[0.5]
    const o={x:a}
    const alias=o
    defer print("done",o)
    errdefer print("failed",alias)
    alias.added={z:42}
    return 1
}
print(test())
"""


def verify_trace(trace, injection, expected_size):
    # Small nodes stay on the page free list. Only the large backing store
    # is returned to the kernel, including after a failed mremap.
    mapping = None
    released = []
    failure = []
    calls = Counter()
    for name, args, result in records(trace):
        calls[name] += 1
        fields = args.split(", ")
        if name == "mremap" and tuple(fields[:2]) != mapping:
            raise ValueError("unexpected growth source")
        if result == "-1":
            failure.append((name, calls[name]))
        elif name == "mmap" and fields[1] == "8192":
            if mapping is not None:
                raise ValueError("unexpected second backing store")
            mapping = (result, "8192")
        elif name == "mremap":
            mapping = (result, fields[2])
        elif name == "munmap":
            released.append(tuple(fields))
    if failure != ([injection] if injection else []) or trace.count("ENOMEM") != len(failure):
        raise ValueError(f"expected {injection}, saw {failure}")
    if (mapping and int(mapping[1])) != expected_size or released != ([mapping] if mapping else []):
        raise ValueError(f"expected one release per backing store, got {mapping}, {released}")


def probe(jx, root, source, cases):
    (root / "main.jx").write_text(source)
    env = {"PATH": "/nonexistent"}
    subprocess.run([jx, "build", "main.jx", "--backend=jx", "-o", "app"],
                   cwd=root, env=env, check=True, timeout=30)
    (root / "main.jx").unlink()
    for injection, size, output, reason in cases:
        cmd = ["strace", "-qq", "-o", "trace", "-e", "trace=mmap,mremap,munmap"]
        if injection:
            name, index = injection
            cmd += ["-e", f"inject={name}:error=ENOMEM:when={index}"]
        out = subprocess.run([*cmd, "./app"], cwd=root, capture_output=True, timeout=10)
        error = f"main.jx:{reason}\n" if reason else ""
        if (out.returncode, out.stdout, out.stderr) != (int(bool(reason)), output.encode(), error.encode()):
            raise ValueError(f"unexpected exit or cleanup for {injection}: {out!r}")
        verify_trace((root / "trace").read_text(), injection, size)
    (root / "app").unlink()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("jx", type=Path)
    jx = parser.parse_args().jx.resolve()
    initial = [(("mmap", i), None, "", "2:19: array allocation failed") for i in (1, 2)]
    arrays = [
        (None, 16384, "done\n1025\n", ""),
        *initial,
        (("mremap", 1), 8192, "done\nfailed 1 1.5\n", "6:26: array allocation failed"),
    ]
    objects = [(None, 8192, "done {x: [0.5], added: {z: 42}}\n1\n", ""), *initial]
    sites = ["3:13", "3:14", "3:14", "7:17", "7:18", "7:18", "7:11", "7:11"]
    for i, site in enumerate(sites, 3):
        output = "failed {x: [0.5]}\ndone {x: [0.5]}\n" if i >= 6 else ""
        objects.append((("mmap", i), 8192, output, f"{site}: object allocation failed"))
    with tempfile.TemporaryDirectory() as directory:
        probe(jx, Path(directory), ARRAY, arrays)
        probe(jx, Path(directory), OBJECT, objects)
    print(f"Verified {len(arrays)} array and {len(objects)} object paths")


if __name__ == "__main__":
    main()
