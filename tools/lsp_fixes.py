#!/usr/bin/env python3
"""Check the editor's warnings, and that each quick fix gives a working program.

Usage: lsp_fixes.py JX
"""
import pathlib
import subprocess
import sys
import tempfile

from lsp_latency import Server


def units(text):
    return len(text.encode("utf-16-le")) // 2


def offset(text, position):
    lines = text.split("\n")
    line = lines[position["line"]]
    kept = next(i for i in range(len(line) + 1) if units(line[:i]) == position["character"])
    return sum(len(x) + 1 for x in lines[:position["line"]]) + kept


def apply(text, edits):
    """Apply edits as LSP says: inserts at one place keep their order."""
    spots = [(offset(text, e["range"]["start"]), offset(text, e["range"]["end"]), e["newText"])
             for e in edits]
    spots = sorted(enumerate(spots), key=lambda s: (s[1][0], s[0]))
    for (_, a), (_, b) in zip(spots, spots[1:]):
        assert a[1] <= b[0], f"overlapping edits {edits}"
    for _, (start, end, new) in reversed(spots):
        text = text[:start] + new + text[end:]
    return text


# The program, the text under each warning, the title of each fix, the program
# after the first fix and its output.
MATH = 'import { sqrt } from "std.math"'
CASES = [
    ("sqr(4.0)\nprint(1)", ["sqr"], ["Change to 'sqrt' and import it from \"std.math\""],
     MATH + "\nsqrt(4.0)\nprint(1)", "1\n"),
    ("// Note.\nprint('🙂', sqrt(4.0))", ["sqrt"], ["Import 'sqrt' from \"std.math\""],
     MATH + "\n// Note.\nprint('🙂', sqrt(4.0))", "🙂 2\n"),
    ("import { min } from 'std.math'\r\nprint(min(1, 2), sqr(4.0))\r\n", ["sqr"],
     ["Change to 'sqrt' and import it from \"std.math\""],
     "import { min, sqrt } from 'std.math'\r\nprint(min(1, 2), sqrt(4.0))\r\n", "1 2\n"),
    ("import { toUpper } from 'std.ascii'\r\nprint(toUpper('a'), sqrt(4.0))\r\n", ["sqrt"],
     ["Import 'sqrt' from \"std.math\""],
     MATH + "\r\nimport { toUpper } from 'std.ascii'\r\nprint(toUpper('a'), sqrt(4.0))\r\n", "A 2\n"),
    ("fn f(count) {\n  return cuont + 1\n}\nprint(f(1))", ["cuont"], ["Change to 'count'"],
     "fn f(count) {\n  return count + 1\n}\nprint(f(1))", "2\n"),
    ("let total = 1\ntotl = 2\nprint(total)", ["totl"], ["Change to 'total'"],
     "let total = 1\ntotal = 2\nprint(total)", "2\n"),
    # A generic method is compiled twice, but warns once.
    ("fn double(v) => [v, v]\nclass Box<T>(v: T) { get() => duoble(this.v) }\n"
     "print(Box(1).get(), Box('s').get())", ["duoble"], ["Change to 'double'"],
     "fn double(v) => [v, v]\nclass Box<T>(v: T) { get() => double(this.v) }\n"
     "print(Box(1).get(), Box('s').get())", "[1, 1] [s, s]\n"),
    # Nothing to suggest, or the arguments are wrong.
    ("fn never() { zzyzx(1) }", ["zzyzx"], [], None, None),
    ("fn add(a, b) => a\nfn never() { add(1); add(1, 2, c: 3) }", ["add", "c"], [], None, None),
    # The name to import is already in use elsewhere in the file.
    ("fn f() { const { sqrt } = { sqrt: 1 }; return sqrt }\nfn never() { sqrt(4.0) }",
     ["sqrt"], [], None, None),
]


def actions(server, uri, range_, **context):
    params = dict(textDocument=dict(uri=uri), range=range_, context=dict(diagnostics=[], **context))
    return server.request("textDocument/codeAction", params)["result"]


def main():
    jx = str(pathlib.Path(sys.argv[1]).resolve())
    with tempfile.TemporaryDirectory() as folder:
        root = pathlib.Path(folder).resolve()
        server = Server(jx, root)
        for i, (source, marked, titles, fixed, output) in enumerate(CASES):
            path = root / f"case{i}.jx"
            uri = server.open(path, source)
            found = server.diagnostics(uri, 1)
            assert all(d["severity"] == 2 and d["source"] == "jx" for d in found), found
            spots = [(offset(source, d["range"]["start"]), offset(source, d["range"]["end"]))
                     for d in found]
            assert [source[a:b] for a, b in spots] == marked, (source, found)
            offered = []
            for d in found:
                got = actions(server, uri, d["range"])
                assert all(a["diagnostics"] == [d] and a["kind"] == "quickfix" for a in got), got
                # An empty selection at either end asks for the same fixes.
                for end in ("start", "end"):
                    spot = dict(start=d["range"][end], end=d["range"][end])
                    assert actions(server, uri, spot) == got
                assert actions(server, uri, d["range"], only=["quickfix"]) == got
                assert actions(server, uri, d["range"], only=["refactor"]) == []
                offered += got
            assert [a["title"] for a in offered] == titles, (source, offered)
            if not offered:
                continue
            assert offered[0]["isPreferred"] is True
            text = apply(source, offered[0]["edit"]["changes"][uri])
            assert text == fixed, text
            server.change(uri, 2, text)
            assert server.diagnostics(uri, 2) == []
            path.write_bytes(text.encode())
            run = subprocess.run([jx, "run", path], capture_output=True, timeout=10)
            assert (run.returncode, run.stdout.decode(), run.stderr) == (0, output, b""), run

        # Several suggestions: none is the preferred one.
        uri = server.open(root / "many.jx", "find('a', 'b')")
        found, = server.diagnostics(uri, 1)
        got = actions(server, uri, found["range"])
        assert len(got) == 2 and not any(a["isPreferred"] for a in got), got
        assert actions(server, uri, dict(start=dict(line=0, character=6), end=dict(line=0, character=9))) == []

        # Errors hide the warnings, and unfinished code has none.
        many = uri
        for version, text in enumerate(["sqr(1)\nlet a = [0]\na[0] = a", "sqr(1)\nlet a ="], 2):
            server.change(many, version, text)
            found, = server.diagnostics(many, version)
            assert found["severity"] == 1, found
            whole = dict(start=dict(line=0, character=0), end=dict(line=1, character=0))
            assert actions(server, many, whole) == []

        # A changed dependency updates the callers, and each file has its own
        # warnings, whether the dependency is checked again or kept.
        lib = "export fn add(a, b = missing) => a\nexport class Base(v = nothing) {}\n"
        lib_uri = server.open(root / "lib.jx", lib)
        assert [d["severity"] for d in server.diagnostics(lib_uri, 1)] == [2, 2]
        main_text = "import { add, Base } from './lib.jx'\nclass Child() : Base() {}\nprint(add(1))"
        main_uri = server.open(root / "main.jx", main_text)
        assert server.diagnostics(main_uri, 1) == []
        server.change(lib_uri, 2, lib.replace("b = missing", "b"))
        assert len(server.diagnostics(lib_uri, 2)) == 1
        found, = server.diagnostics(main_uri, 1)
        assert found["message"] == "'add' expects 2 arguments, got 1" and found["severity"] == 2
        server.change(main_uri, 2, main_text + "\nprint(totl)")
        assert [d["message"] for d in server.diagnostics(main_uri, 2)] == [
            "'add' expects 2 arguments, got 1", "unknown variable 'totl'"]
        server.close()
    print("ok")


if __name__ == "__main__":
    main()
