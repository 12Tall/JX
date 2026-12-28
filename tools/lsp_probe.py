"""Exercise the public stdio protocol with an independent, offline client."""
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile


def borrow_diagnostic(jx, caller, original, edited):
    """Check both snapshots outside the language server's workspace."""
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        (root / "main.jx").write_text(caller)
        for source, status in [(original, 0), (edited, 1)]:
            (root / "lib.jx").write_text(source)
            result = subprocess.run([jx, "--diagnostic=json", "check", "main.jx"],
                                    cwd=root, capture_output=True, timeout=5)
            assert result.returncode == status, result
    error = json.loads(result.stderr)
    assert error["source"] == "main.jx" and error["message"].startswith("borrow conflict:"), error
    # The caller is ASCII, so CLI columns map directly to UTF-16 after rebasing.
    start = dict(line=error["line"] - 1, character=error["column"] - 1)
    end = dict(line=start["line"], character=start["character"] + 1)
    return dict(source="jx", severity=1, code=error["code"], message=error["message"],
                range=dict(start=start, end=end))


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
        items = request("textDocument/completion", params)["result"]
        # Items that add an import are not in scope yet.
        return {item["label"] for item in items if "additionalTextEdits" not in item}

    def predicted(line, character):
        params = dict(textDocument=doc, position=dict(line=line, character=character))
        items = request("textDocument/inlineCompletion", params)["result"]["items"]
        return [item["insertText"] for item in items]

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
fn 加(x:i32, ...values) {
    const local = 42
    print("🙂//", local, values) /* 中文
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
        assert {"x", "local", "root", "加", "values"} <= labels_at(3, 20)
        assert not {"x", "local", "sqrt", "values"} & labels_at(6, 0)
        decl = query("definition", 3, 28)["result"]
        assert decl["range"]["start"] == dict(line=1, character=15), decl
        edits = query("rename", 3, 28, newName="items")["result"]["changes"][uri]
        assert sorted(e["range"]["start"]["line"] for e in edits) == [1, 3], edits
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
                               ("local", "variable"), ("values", "variable"), ("...", "operator"), ("42", "number"), ('"🙂//"', "string"),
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
print(f(n), a.name)
print(a?.name ?? "none")"""
        change(uri, 6, program)
        assert not diagnostics(uri, 6)
        assert {"size", "name"} <= labels_at(9, 14)
        assert {"size", "name"} <= labels_at(10, 9)
        assert query("definition", 10, 10)["result"] == query("definition", 9, 15)["result"]
        assert query("definition", 10, 10)["result"]["uri"] == dep_uri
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

        # The export name and parameters stay fixed. Only the implementation
        # changes which array element is borrowed or whether the helper writes.
        for version, original, edited, binding, use in [
            (7, "export fn at(a:i32[])=>&a[1]", "export fn at(a:i32[])=>&a[0]",
             "at(a)", "raw p[0]++"),
            (11, "export fn at(p)=>raw p[0]", "export fn at(p){raw p[0]++}",
             "&a[0]", "at(p)"),
        ]:
            caller = f"""import {{at}} from './lib'
{{
    const a:i32[]=[3,7]
    const p={binding}
    print(a[0])
    {use}
}}"""
            expected = [borrow_diagnostic(Path(command[0]).resolve(), caller, original, edited)]
            dep.write_text(original)
            change(uri, version, caller)
            assert diagnostics(uri, version) == []
            send("textDocument/didOpen", dict(textDocument=dict(
                uri=dep_uri, languageId="jx", version=version, text=original)))
            assert diagnostics(dep_uri, version) == []
            assert diagnostics(uri, version) == []
            for step, (body, errors) in enumerate([(edited, expected), (original, []),
                                                   (edited, expected)], 1):
                change(dep_uri, version + step, body)
                assert diagnostics(dep_uri, version + step) == []
                actual = diagnostics(uri, version)
                assert actual == errors, (version, step, actual, errors)
            # A stale undo must neither publish diagnostics nor replace the
            # edited buffer. Recheck the same caller to observe the stored body.
            change(dep_uri, version + 2, original)
            change(uri, version + 1, caller)
            assert diagnostics(uri, version + 1) == expected
            assert dep.read_text() == original
            send("textDocument/didClose", dict(textDocument=dict(uri=dep_uri)))
            assert diagnostics(dep_uri) == []
            assert diagnostics(uri, version + 1) == []
        change(uri, version + 2, "fn next(x:?i32):i32 => x+1")
        errors = diagnostics(uri, version + 2)
        assert len(errors) == 1 and "null check" in errors[0]["message"], errors
        change(uri, version + 3, "fn next(x:?i32):i32 {if x==null {return 0};return x+1}")
        assert diagnostics(uri, version + 3) == []
        # Recheck an unchanged caller against an unsaved return annotation.
        v = version + 4
        dep.write_text("export fn lookup():i32=>1")
        caller = 'import {lookup as read} from "./lib"\nprint(read()+1)'
        change(uri, v, caller)
        assert diagnostics(uri, v) == []
        send("textDocument/didOpen", dict(textDocument=dict(
            uri=dep_uri, languageId="jx", version=v, text="export fn lookup():?i32=>null")))
        assert diagnostics(dep_uri, v) == []
        errors = diagnostics(uri, v)
        assert len(errors) == 1 and "null check" in errors[0]["message"], errors
        assert errors[0]["range"]["start"] == dict(line=1, character=6), errors
        assert "lookup():?i32" in query("hover", 1, 7)["result"]["contents"]["value"]
        change(dep_uri, v + 1, "export fn lookup():i32=>2")
        assert diagnostics(dep_uri, v + 1) == []
        assert diagnostics(uri, v) == []
        change(dep_uri, v + 2, "export fn lookup():?i32=>null")
        assert diagnostics(dep_uri, v + 2) == []
        assert diagnostics(uri, v) == errors
        # Keep the caller unchanged while only the inferred result changes.
        for offset, fallback in enumerate(("", " ?? 1", ""), start=3):
            change(dep_uri, v + offset, f"export fn lookup()=>inner(){fallback}\nfn inner()=>null")
            assert diagnostics(dep_uri, v + offset) == []
            assert diagnostics(uri, v) == ([] if fallback else errors)
        send("textDocument/didClose", dict(textDocument=dict(uri=dep_uri)))
        assert diagnostics(dep_uri) == []
        assert diagnostics(uri, v) == []
        # An unsaved change to an imported body can affect the caller even
        # with an unchanged signature. Closing restores the on-disk body.
        store = "export fn store(a,n:?i32){a[0]=n"
        dep.write_text(store + " ?? 0}")
        change(uri, v + 1, 'import {store as write} from "./lib"\n'
               'const a=[1,"x"]\nwrite(a,0)\nprint(a[0]+1)')
        assert diagnostics(uri, v + 1) == []
        send("textDocument/didOpen", dict(textDocument=dict(
            uri=dep_uri, languageId="jx", version=v + 6, text=store + "}")))
        assert diagnostics(dep_uri, v + 6) == []
        errors = diagnostics(uri, v + 1)
        assert len(errors) == 1 and "null check" in errors[0]["message"], errors
        assert errors[0]["range"]["start"]["line"] == 3, errors
        change(dep_uri, v + 7, store + " ?? 0}")
        assert diagnostics(dep_uri, v + 7) == []
        assert diagnostics(uri, v + 1) == []
        change(dep_uri, v + 8, store + "}")
        assert diagnostics(dep_uri, v + 8) == []
        assert diagnostics(uri, v + 1) == errors
        send("textDocument/didClose", dict(textDocument=dict(uri=dep_uri)))
        assert diagnostics(dep_uri) == []
        assert diagnostics(uri, v + 1) == []
        # Predictions only append to a line, outside strings and comments.
        change(uri, v + 2, "const 总数 = 1\nprint(总数)\npri\n// pri\nprint(总")
        diagnostics(uri, v + 2)
        assert predicted(2, 3) == ["nt(总数)"]
        assert predicted(4, 7) == ["数)"]
        assert not predicted(2, 1) and not predicted(3, 6)
        send("textDocument/didClose", dict(textDocument=doc))
        assert diagnostics(uri) == []
        assert request("textDocument/formatting", fmt)["error"]["code"] == -32602
        scratch = "untitled:inferred.jx"
        send("textDocument/didOpen", dict(textDocument=dict(
            uri=scratch, languageId="jx", version=1, text="fn read()=>null\nprint(read()+1)")))
        errors = diagnostics(scratch, 1)
        assert len(errors) == 1 and "null check" in errors[0]["message"], errors
        change(scratch, 2, "fn read(b:bool){if b{return 1}}\nprint(read(false)+1)")
        errors = diagnostics(scratch, 2)
        assert len(errors) == 1 and "null check" in errors[0]["message"], errors
        change(scratch, 3, "fn read()=>null\nprint((read() ?? 0)+1)")
        assert diagnostics(scratch, 3) == []
        base = ("interface Read {call(n:i32):?i32}\n"
                "const read=fn Read(n)=>n<0?null:n\n"
                "const xs=[read(0),read(-1)]\n")
        for version, expr in enumerate(("read(0)", "read.call(0)", "xs[0]"), start=4):
            change(scratch, version, base + f"print({expr}+1)")
            errors = diagnostics(scratch, version)
            assert len(errors) == 1 and "null check" in errors[0]["message"], errors
            assert errors[0]["range"]["start"]["line"] == 3, errors
        change(scratch, 7, base + "print((xs[0] ?? 0)+1)")
        assert diagnostics(scratch, 7) == []
        # Change just the write through an inner alias. The use site
        # must gain and then lose a diagnostic without editing the read.
        rows = 'fn read():?i32=>null\nconst xs=[[1,"label"]]\nconst row=xs[0]\n'
        use = '\nprint(xs[0][0]+1)'
        change(scratch, 8, rows + 'row[0]=read()' + use)
        errors = diagnostics(scratch, 8)
        assert len(errors) == 1 and "null check" in errors[0]["message"], errors
        assert errors[0]["range"]["start"]["line"] == 4, errors
        change(scratch, 9, rows + 'row[0]=read() ?? 0' + use)
        assert diagnostics(scratch, 9) == []
        history = 'fn save(n:?i32) {const xs:i32[]=[];const alias=xs;'
        change(scratch, 10, history + 'alias.push(n)}')
        errors = diagnostics(scratch, 10)
        assert len(errors) == 1 and "null check" in errors[0]["message"], errors
        change(scratch, 11, history + 'alias.push(n ?? 0)}')
        assert diagnostics(scratch, 11) == []
        # Editing only the callee must invalidate the caller's read.
        caller = '\nconst a=[1,"x"]\nstore(a,0)\nprint(a[0]+1)'
        change(scratch, 12, 'fn store(dst,n:?i32){dst[0]=n}' + caller)
        errors = diagnostics(scratch, 12)
        assert len(errors) == 1 and "null check" in errors[0]["message"], errors
        assert errors[0]["range"]["start"]["line"] == 3, errors
        change(scratch, 13, 'fn store(dst,n:?i32){dst[0]=n ?? 0}' + caller)
        assert diagnostics(scratch, 13) == []
        # Changing only the value argument can toggle a dynamic write.
        helper = 'fn copy(dst,x){dst[0]=x}\nfn read():?i32=>null\nconst a=[1,"x"]\n'
        for version, value in enumerate(("41", "read()", "read() ?? 0", "null"), start=14):
            change(scratch, version, helper + f'copy(x:{value},dst:a)\nprint(a[0]+1)')
            errors = diagnostics(scratch, version)
            if value in ("41", "read() ?? 0"):
                assert errors == [], errors
            else:
                assert len(errors) == 1 and "null check" in errors[0]["message"], errors
                assert errors[0]["range"]["start"]["line"] == 4, errors
        # Supplying a named override bypasses the default. Editing the
        # default alone must also invalidate the caller's array read.
        for version, (default, args, unsafe) in enumerate((
                ("null", "a", True), ("null", "x:0,dst:a", False),
                ("41", "a", False), ("null", "a", True)), start=18):
            change(scratch, version, f'fn copy(dst,x={default}){{dst[0]=x}}\n'
                   f'const a=[1,"x"]\ncopy({args})\nprint(a[0]+1)')
            errors = diagnostics(scratch, version)
            if unsafe:
                assert len(errors) == 1 and "null check" in errors[0]["message"], errors
                assert errors[0]["range"]["start"]["line"] == 3, errors
            else:
                assert errors == [], errors
        prefix = 'fn store(dst,x=null){dst[0]=x}\nconst a=[1,"x"]\n'
        for version, (args, unsafe) in enumerate((
                ("...[]", True), ("...[41]", False), ("...[],null", True),
                ("...[...[41]]", False)), start=22):
            change(scratch, version, prefix + f'store(...[a],{args})\nprint(a[0]+1)')
            errors = diagnostics(scratch, version)
            if unsafe:
                assert len(errors) == 1 and "null check" in errors[0]["message"], errors
                assert errors[0]["range"]["start"]["line"] == 3, errors
            else:
                assert errors == [], errors
        prefix = 'fn store(x,...rows){rows[1][0]=x}\nconst a=[1,"a"]\nconst b=[2,"b"]\n'
        for version, (args, row, unsafe) in enumerate((
                ("null,a,b", "b", True), ("null,a,b", "a", False),
                ("...[null,b,a]", "a", True), ("41,b,a", "a", False)), start=26):
            change(scratch, version, prefix + f'store({args})\nprint({row}[0]+1)')
            errors = diagnostics(scratch, version)
            if unsafe:
                assert len(errors) == 1 and "null check" in errors[0]["message"], errors
                assert errors[0]["range"]["start"]["line"] == 4, errors
            else:
                assert errors == [], errors
        for version, (body, unsafe) in enumerate((
                ("xs[0][0]=xs[1]", True), ("xs[0][0]=xs[2]", False),
                ("xs[2]=xs[1];xs[0][0]=xs[2]", True),
                ("xs[3]=xs[1];xs[0][0]=xs[2]", False)), start=30):
            change(scratch, version, f'fn put(...xs){{{body}}}\nconst a=[0,"a"]\n'
                   'put(a,null,41,1)\nprint(a[0]+1)')
            errors = diagnostics(scratch, version)
            if unsafe:
                assert len(errors) == 1 and "null check" in errors[0]["message"], errors
                assert errors[0]["range"]["start"]["line"] == 3, errors
            else:
                assert errors == [], errors
        send("textDocument/didClose", dict(textDocument=dict(uri=scratch)))
        assert diagnostics(scratch) == []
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
