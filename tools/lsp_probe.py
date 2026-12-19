"""Exercise the public stdio protocol with an independent, offline client."""
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile


def session(command, root):
    main = root / "未保存 1.jx"
    main.write_text("print(123)")
    uri = main.as_uri()
    dep = root / "lib.jx"
    dep_uri = dep.as_uri()
    doc = dict(uri=uri)
    server = subprocess.Popen(command, cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE)

    def write(data):
        server.stdin.write(f"content-length: {len(data)}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n".encode())
        server.stdin.write(data)
        server.stdin.flush()

    def send(method, params=None, **properties):
        msg = dict(jsonrpc="2.0", method=method, params=params or {}, **properties)
        write(json.dumps(msg, ensure_ascii=False).encode())

    def read():
        header = server.stdout.readline()
        assert header.startswith(b"Content-Length: "), header
        size = int(header.split(b":")[1])
        assert server.stdout.readline() == b"\r\n"
        msg = json.loads(server.stdout.read(size))
        assert msg["jsonrpc"] == "2.0"
        return msg

    def request(method, params=None, key=1):
        send(method, params, id=key)
        reply = read()
        assert reply["id"] == key, reply
        return reply

    def diagnostics(target, version=None):
        msg = read()
        assert msg["method"] == "textDocument/publishDiagnostics", msg
        data = msg["params"]
        assert data["uri"] == target and data.get("version") == version, data
        return data["diagnostics"]

    def change(target, version, text):
        send("textDocument/didChange", dict(textDocument=dict(uri=target, version=version),
                                            contentChanges=[dict(text=text)]))

    def labels_at(line, character):
        params = dict(textDocument=doc, position=dict(line=line, character=character))
        return {item["label"] for item in request("textDocument/completion", params)["result"]}

    def query(method, line, character, target=uri, **params):
        params.update(textDocument=dict(uri=target), position=dict(line=line, character=character))
        return request("textDocument/" + method, params)

    try:
        write(b"{")
        assert read()["error"]["code"] == -32700
        assert request("unknown")["error"]["code"] == -32002
        init = request("initialize", dict(capabilities={}), 'a"中')["result"]
        assert init["capabilities"]["textDocumentSync"] == 1
        assert init["capabilities"]["documentFormattingProvider"]
        for feature in ("definition", "references", "hover", "rename"):
            assert init["capabilities"][feature + "Provider"]
        send("initialized")
        send("$/cancelRequest", dict(id=22))
        assert request("unknown")["error"]["code"] == -32601
        prefix = "print('中🙂'); let n="
        bad = "// before\r\n" + prefix + "undefined"
        send("textDocument/didOpen", dict(textDocument=dict(doc, languageId="jx", version=1, text=bad)))
        error, = diagnostics(uri, 1)
        assert "null" in error["message"] and error["severity"] == 1
        assert error["range"]["start"] == dict(line=1, character=len(prefix.encode("utf-16-le")) // 2), error
        fmt = dict(textDocument=doc, options=dict(tabSize=4, insertSpaces=True))
        assert request("textDocument/formatting", fmt)["result"] == []
        change(uri, 2, "let 名='🙂';")
        assert diagnostics(uri, 2) == []
        change(uri, 1, bad)  # stale, must not replace the newer version
        edit, = request("textDocument/formatting", fmt)["result"]
        assert edit["range"]["end"] == dict(line=0, character=11), edit
        assert edit["newText"] == "let 名 = '🙂'", edit
        sym, = request("textDocument/documentSymbol", dict(textDocument=doc))["result"]
        assert sym["name"] == "名" and sym["location"]["range"]["start"]["character"] == 4
        labels = labels_at(0, 0)
        assert {"null", "名", "fn", "try", "catch", "throw"} <= labels and "undefined" not in labels
        change(uri, 3, "import {n} from './lib'\nprint(n)")
        assert "cannot resolve" in diagnostics(uri, 3)[0]["message"]
        valid = "import {writeTextNew} from 'std.fs'\nexport const n=42\nconst bytes,e=writeTextNew('ran','oops')"
        send("textDocument/didOpen", dict(textDocument=dict(uri=dep_uri, version=4, languageId="jx", text=valid)))
        assert diagnostics(dep_uri, 4) == []
        assert diagnostics(uri, 3) == []
        change(dep_uri, 5, "export const n=")
        assert diagnostics(dep_uri, 5)
        assert "lib.jx" in diagnostics(uri, 3)[0]["message"]
        dep.write_text("export const n=5")
        send("textDocument/didClose", dict(textDocument=dict(uri=dep_uri)))
        assert diagnostics(dep_uri) == []
        assert diagnostics(uri, 3) == []
        assert query("definition", 1, 6)["result"]["uri"] == dep_uri
        sample = """import {sqrt as root} from 'std.math'
fn 加(x:i32) {
    const local = 42
    print("🙂//", local) /* 中文
comment */ return x
}
print(JSON.has({}, "key"))
try { throw "x" } catch (reason) {
    print(reason)
}
print(1)"""
        change(uri, 4, sample)
        diagnostics(uri, 4)
        assert {"sqrt", "sin", "cos"} <= labels_at(0, 8)
        assert {"x", "local", "root", "加"} <= labels_at(3, 20)
        assert not {"x", "local", "sqrt"} & labels_at(6, 0)
        assert "reason" in labels_at(8, 4) and "reason" not in labels_at(10, 0)
        decl = query("definition", 8, 12)["result"]
        assert decl["range"]["start"] == dict(line=7, character=25), decl
        assert labels_at(6, 11) == {"has", "parse", "stringify"}
        assert not labels_at(3, 14) and not labels_at(4, 3)
        provider = init["capabilities"]["semanticTokensProvider"]
        assert provider["full"]
        types = provider["legend"]["tokenTypes"]
        data = request("textDocument/semanticTokens/full", dict(textDocument=doc))["result"]["data"]
        line = col = 0
        spans = {}
        for i in range(0, len(data), 5):
            dy, dx, length, kind, flags = data[i:i+5]
            line += dy
            col = dx if dy else col + dx
            raw = sample.splitlines()[line].encode("utf-16-le")
            assert length and (col + length) * 2 <= len(raw) and not flags
            spans[raw[col*2:(col+length)*2].decode("utf-16-le")] = types[kind]
        for fragment, kind in [("fn", "keyword"), ("try", "keyword"), ("catch", "keyword"), ("throw", "keyword"), ("加", "function"), ("i32", "type"),
                               ("local", "variable"), ("42", "number"), ('"🙂//"', "string"),
                               ("/* 中文", "comment"), ("comment */", "comment")]:
            assert spans.get(fragment) == kind, spans
        change(uri, 5, "JSON.")
        assert diagnostics(uri, 5)
        assert labels_at(0, 5) == {"has", "parse", "stringify"}
        module = "/// 计算两倍\nexport fn twice(n:i32):i32 => n+n\nexport class User(name:string) { size() => 1 }"
        send("textDocument/didOpen", dict(textDocument=dict(uri=dep_uri, version=6, languageId="jx", text=module)))
        assert not diagnostics(dep_uri, 6)
        program = """import {twice as double, User} from "./lib"
const a = User("林")
const n = 10
fn f(n:i32) {
    const obj = {n, flag: true}
    print("🙂", n, obj.n, double(n)) // n
    { let n = 4; print(n) }
    return n
}
print(f(n), a.name)"""
        change(uri, 6, program)
        assert not diagnostics(uri, 6)
        assert {"size", "name"} <= labels_at(9, 14)
        assert labels_at(5, 24) == {"n", "flag"}
        double = program.splitlines()[5].index("double") + 1
        hover = query("hover", 5, double)["result"]["contents"]["value"]
        assert "twice(n:i32)" in hover and "计算两倍" in hover, hover
        definition = query("definition", 5, double)["result"]
        assert definition["uri"] == dep_uri and definition["range"]["start"] == dict(line=1, character=10)
        refs = query("references", 1, 11, dep_uri, context=dict(includeDeclaration=False))["result"]
        assert len(refs) == 1 and refs[0]["range"]["start"] == dict(line=5, character=double), refs
        assert query("prepareRename", 5, double)["result"]["start"]["line"] == 5
        local = query("rename", 5, double, newName="两倍")["result"]["changes"]
        assert list(local) == [uri] and len(local[uri]) == 2
        original = query("rename", 1, 10, dep_uri, newName="twiceValue")["result"]["changes"]
        assert len(original[dep_uri]) == len(original[uri]) == 1
        assert original[uri][0]["range"]["start"]["character"] == 8
        changes = query("rename", 7, 11, newName="count")["result"]["changes"][uri]
        assert sorted(e["range"]["start"]["line"] for e in changes) == [3, 4, 5, 5, 7], changes
        assert any(e["newText"] == "n: count" for e in changes)
        assert query("rename", 7, 11, newName="obj")["error"]["code"] == -32803
        for invalid in ["let", "x.y", "undefined", "a b", ""]:
            assert query("rename", 7, 11, newName=invalid)["error"]["code"] == -32602
        assert query("definition", 6, 23)["result"]["range"]["start"]["line"] == 6
        assert query("hover", 5, 12)["error"]["code"] == -32602  # inside the surrogate pair
        assert query("hover", 5, 13)["result"] is None
        assert dep.read_text() == "export const n=5"
        send("textDocument/didClose", dict(textDocument=dict(uri=dep_uri)))
        assert not diagnostics(dep_uri)
        assert diagnostics(uri, 6)
        send("textDocument/didClose", dict(textDocument=doc))
        assert diagnostics(uri) == []
        assert request("textDocument/formatting", fmt)["error"]["code"] == -32602
        assert request("shutdown", key=0)["result"] is None
        assert request("initialize")["error"]["code"] == -32600
        send("exit")
        assert server.wait(timeout=5) == 0 and server.stdout.read() == b""
        assert main.read_text() == "print(123)" and not (root / "ran").exists()
    finally:
        if server.poll() is None:
            server.kill()
        server.wait()


def installed(dist, root):
    # Exercise the real installer against the local archive, offline.
    curl = root / "curl"
    curl.write_text("""#!/bin/sh
set -eu
test "$1" = -sSfL && test "$3" = -o
cp "$DIST/${2##*/}" "$4"
""")
    curl.chmod(0o755)
    target = root / "local bin"
    env = dict(PATH=f"{root}:/usr/bin:/bin", HOME=str(root), DIST=str(dist.resolve()))
    installer = Path(__file__).resolve().parents[1] / "install.sh"

    def install():
        return subprocess.run(["sh", installer, "--dir", target], env=env, cwd=root,
                              check=True, capture_output=True)

    install()
    launcher = target / "jx-lsp"
    assert os.readlink(launcher) == "jx"
    install()
    assert os.readlink(launcher) == "jx"
    version = subprocess.check_output([target / "jx", "--version"])
    assert subprocess.check_output([launcher, "--version"]) == version.replace(b"jx ", b"jx-lsp ")
    session([launcher, "--stdio"], root)
    launcher.unlink()
    launcher.write_text("custom")
    assert b"jx lsp" in install().stderr
    assert launcher.read_text() == "custom"


if __name__ == "__main__":
    signal.alarm(30)
    with tempfile.TemporaryDirectory(prefix="jx lsp ") as folder:
        if sys.argv[1] == "--install":
            installed(Path(sys.argv[2]), Path(folder))
        else:
            session([str(Path(sys.argv[1]).absolute()), *sys.argv[2:]], Path(folder))
