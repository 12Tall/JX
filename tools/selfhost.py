"""Build and verify three JX compiler generations, without modifying the seed."""
import argparse
import hashlib
from pathlib import Path
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[1]
DRIVER = "compiler/compile.jx"
SAMPLES = ("answer", "scalar", "scalar_loop", "scalar_bits", "recursion",
           "control_flow", "loop", "tail", "inference", "operators", "ordering", "lexer")
UNICODE = r'''import {isAlphabetic, isAlphanumeric, isWhitespace, quoteChar} from "std.unicode"
for s in ["", "a", "文π𐐀", "字２", "ᛮ", "a1", " ", "\r\n\t　", "字 ", "🙂"] {
    print(isAlphabetic(s), isAlphanumeric(s), isWhitespace(s))
}
for ch in "a'\"\\\n\r\t甲🙂́　" {
    const q = quoteChar(ch)
    print(q, q.length)
}
print(0x00000000, 0x7fffffff, 0x80000000, 0xffff_ffff, 0o37777777777)
print(0b11111111111111111111111111111111, 0x5f5e100, 0x10000000)
'''
SERVICES = r'''import {argCount, arg, setExitCode} from "std.process"
import {readText, writeTextNew} from "std.fs"
import {readStdin, writeStdout, writeStderr} from "std.io"
const path, missing = arg(0)
if missing != null { print(missing); setExitCode(1) }
else {
    const _, bad = arg(-1)
    const _, past = arg(argCount())
    print(argCount(), bad, past)
    const data, inputError = readStdin(7)
    if inputError != null { print(inputError) }
    else {
        const count, error = writeTextNew(path, data)
        if error != null { print(error) }
        else { print(count) }
    }
    const text, failed = readText(path, 7)
    if failed != null { print(failed) }
    else {
        const n, err = writeStdout(text)
        if err != null { print(err) }
        else { print(n, text.length) }
    }
    const _, limit = readText(path, -1)
    const _, small = readText(path, 6)
    const _, invalid = readText("", 10)
    const _, badText = readText("bad-utf8", 4)
    const _, collision = writeTextNew(path, "changed")
    print(limit, small, invalid, badText, collision)
    const _, e = writeStderr("stderr\n")
    if e != null { print(e) }
    setExitCode(37)
}
'''

CLASSES = '''let calls = 0
fn next(): i32 { calls++; return calls }
fn pick(x = next(), y = x) => y
fn end() {}
fn early() { return; }
class Counter(value: i32 = next(), name: string = "甲") {
    add(n: i32 = 2): i32 { value += n; return value }
    down(n: i32, acc: i32 = 0): i32 => n == 0 ? acc : down(n - 1, acc + 1)
}
class Other(name: string, value: i32) {
    add(n: i32 = 4): i32 => value + n
}
class Empty
print(pick(null), pick(), pick(3, null), calls, end(), early())
const c = Counter()
const alias = c
alias.value += 1
const d = Other("乙", 10)
print(c.add(), d.add(), alias == c, c == Counter(5), Empty() == Empty())
print(c, d, [c], String(c), c.down(50000), calls)
'''
STRINGS = '''import { split, replaceAll } from "std.string"
import { utf8Length, utf8ByteAt } from "std.unicode"
import { isAscii, codeAt } from "std.ascii"
const s = "甲🙂Aé甲!"
print(s.length,s[1],s[2],s[3],s.slice(1,4),s.indexOf("Aé"))
print(s.indexOf("!"),s.indexOf(""),s.indexOf("🙂B"),"".indexOf(""))
print(s.slice(0,0),s.slice(6,6),"["+s+"]",s.slice(0,6)==s)
print("a"+"b" == "ab", "ab"!="ab",""=="")
for ch,i in s { print(i,ch) }
print(split(s,""),split(s,"甲"),split("a🙂🙂b🙂","🙂"),split("",""),split("",","))
print(split("aabababa","aba"))
print(replaceAll(s, "甲", "汉字"), replaceAll(s,"","|"), replaceAll("","","abc"))
print(replaceAll("aaaaa", "aa", "xy"), replaceAll("aa", "a", ""), replaceAll("", "1", "x"))
const n = -2147483648
print(String(n), String(true), String(false), String(null), String(0), String("汉"))
const list = [[12], [34, 56]]
print(`x=${n} 💡${s} ${list} ${false}`, String(list), list[1][0])
print(utf8Length(s), isAscii(s), isAscii("abc"), codeAt("abc",1))
for i in 0..utf8Length(s) {print(utf8ByteAt(s,i))}
'''
ARRAYS = '''let calls = 0
fn index(): i32 { calls++; return 0 }
fn mutate(xs: i32[]): i32 {
    xs[index()] += 2
    xs.push(45)
    return xs.length
}
const xs: i32[] = [10, 11, 12]
const alias = xs
print(xs, mutate(xs), alias == xs, xs.pop(), calls)
for item, i in xs {
    xs[i]++
    xs.push(item)
    print(item, i, xs.length)
}
print(xs, xs == [13, 12, 13, 12, 11, 12])
const empty: i32[] = []
print(empty, empty.length)
for i in 0..5000 { empty.push(i) }
print(empty[0], empty[1024], empty.pop(), empty.length)
const nested = [[1, 2], [3]]
nested[0][1] = -100
print(nested, [["a", "b"], ["c"]], [true, !true], "abc".length)
'''
CONTROL = '''import { mark as record } from "./labels"
let sum = 0
for value, index in 10..13 {
    switch (record(index)) {
        case record(0): sum += value; continue;
        default: sum += 100;
        case record(2): sum += value;
        case record(3): sum += 1; break;
    }
    for (let i = 0; i < 4; i++) {
        if (i == 1) continue;
        if (i == 3) break;
        sum += i
    }
}
let count = 0
do {
    count++
    if count == 1 { continue }
    sum += count
} while (count < 3)
print(sum, count)
'''
BOUNDARIES = r'''fn choose(flag: bool): string => flag ? "two words" : ""
print("", choose(false), choose(true), "line\nslash\\n\rend")
print(0, 0xffffffff, -2147483648, 2147483647, -7 % 3, ~0)
print(1 <= 2, 2 >= 3, -2 > -3, !false, true != false)
print("x" == "x", "x" == "y", null)
print()
'''
ERRORS = {
    "removed": ("print(undefined)", "'undefined' was removed, use null"),
    "syntax": ("fn broken() {", "expected '}'"),
    "unicode": ("const 名 = 1\r\nprint(1__2)", "2:8: numeric separator"),
    "digit": ("const n = 0b102", "invalid digit '2'"),
    "name": ("print(noSuchName)", "unknown name 'noSuchName'"),
    "const": ("const a = 1\na++", "cannot assign to 'a'"),
    "type": ("const x: Missing = 1", "unknown type 'Missing'"),
    "arity": ("fn f(x) => x\nf()", "wrong argument count"),
    "scope": ("if true { const x = 1 }\nprint(x)", "unknown name 'x'"),
    "private": ('import {hidden} from "./fixture"', "does not export hidden"),
    "absent": ('import {bad} from "./missing"', "missing.jx: NotFound"),
    "cycle": ('import {bad} from "./dir/../cycle"', "cyclic import"),
    "unsupported": ('import {chart} from "std.tui"', "unsupported import"),
    "generic": ("class Box<T>(x:T)", "generic declaration"),
}
EXTRA = '''import {Counter as C, bump} from "./fixture"
import {get} from "./fixture.jx"
const bank = C(4)
const data: i32[] = [7, 11]
data[bump()] += bank.next()
for i in 0..5 {
    if i == 1 { continue }
    if i == 4 { break }
    let j = 0
    while j < 2 { j++; if j == 1 { continue }; data[1]++ }
}
print(data, get(), bank.value)
for ch, i in "甲🙂" { print(i, ch) }
print("one\\ntwo\\\\nthree\\t\\r")
'''
FIXTURE = '''let count = 0
fn hidden() => 2
export fn bump() { count++; return 0 }
export fn get() => count
export class Counter(value: i32 = 0) {
    next(): i32 { value++; return value }
}
'''


def require(condition, reason):
    if not condition:
        raise RuntimeError(reason)


def run(cwd, args, status=0):
    # Only rustc, invoked separately before bootstrapping, inherits PATH.
    result = subprocess.run(args, cwd=cwd, env={}, stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=120)
    require(result.returncode == status and (status or not result.stderr),
            f"{args}: status {result.returncode}, stderr {result.stderr[:500]!r}")
    return result.stdout, result.stderr


def compare(paths):
    baseline = paths[0].read_bytes()
    for path in paths[1:]:
        require(path.read_bytes() == baseline, f"{path} differs from {paths[0]}")
    return baseline


def native_build(out, host, stages, path, name):
    objects, executables = [], []
    for i, compiler in enumerate(stages):
        obj = out / f"{name}-{i}.jxe"
        exe = out / f"{name}-native-{i}"
        run(out, [compiler, path, obj, "--native"])
        run(out, [host, "link", obj, exe])
        objects.append(obj)
        executables.append(exe)
    raw = compare(objects)
    binary = compare(executables)
    require(raw == b"JXE1\n" + binary.hex().encode() + b"\n", f"host altered {name}")
    check_elf(binary)
    return executables


def check_elf(binary):
    require(176 < len(binary) <= 1 << 20 and binary.startswith(b"\x7fELF\x02\x01\x01")
            and binary[16:24] == b"\x02\0\x3e\0\x01\0\0\0"
            and binary[52:58] == b"\x40\0\x38\0\x02\0"
            and binary[64:72] == b"\x01\0\0\0\x05\0\0\0"
            and int.from_bytes(binary[24:32], "little") == 0x4000B0
            and int.from_bytes(binary[96:104], "little") == len(binary)
            and binary[120:128] == b"\x51\xe5\x74\x64\x06\0\0\0", "invalid ELF")


def native_generations(seed, out):
    # This runs before rustc or jxb is invoked. The compiler emits every
    # byte of the image. Decode only the canonical transport of trusted
    # builds and compare each subsequent image before executing it.
    compilers, objects = [], []
    driver = [seed, "run", DRIVER, "--"]
    for i in range(1, 4):
        obj = out / f"native{i}.jxe"
        exe = out / f"native{i}"
        require(run(out, [*driver, DRIVER, obj, "--native"]) == (b"", b""), "native rebuild")
        raw = obj.read_bytes()
        binary = bytes.fromhex(raw[5:-1].decode("ascii"))
        require(raw == b"JXE1\n" + binary.hex().encode() + b"\n", "malformed native transport")
        check_elf(binary)
        if objects:
            compare([objects[0], obj])
        with exe.open("xb") as output:
            output.write(binary)
        exe.chmod(0o700)
        compilers.append(exe)
        objects.append(obj)
        driver = [exe]
    binary = compare(compilers)
    require(b"JXB1\nfn " not in binary, "unexpected embedded bytecode")
    print(f"Native 1/2/3 identical: {len(binary)} bytes ELF, SHA-256 {hashlib.sha256(binary).hexdigest()}")
    return compilers


def native_services(seed, out, host, stages):
    (out / "services.jx").write_text(SERVICES)
    (out / "bad-utf8").write_bytes(b"\xed\xa0\x80")
    data = "甲🙂".encode()
    expected = (b"1 ArgOutOfRange ArgOutOfRange\n7\n" + data +
                b"7 2\nInvalidLimit TooLarge InvalidPath InvalidUtf8 AlreadyExists\n")
    tools = [[seed, "run", "services.jx", "--"]]
    tools.extend([exe] for exe in native_build(out, host, stages, "services.jx", "services"))
    for i, tool in enumerate(tools):
        dest = out / f"输出-{i}"
        result = subprocess.run([*tool, dest], cwd=out, env={}, input=data,
                                capture_output=True, timeout=20)
        require(result.returncode == 37 and result.stdout == expected and
                result.stderr == b"stderr\n" and dest.read_bytes() == data, f"file ABI: {result}")
        require(run(out, [*tool, b"\xff"], 1) == (b"InvalidUtf8\n", b""), "invalid argv")
    for compiler in stages:
        result = run(out, [compiler, "bad-utf8", "bad-output.jxb"], 1)
        require(b"InvalidUtf8" in result[1] and not (out / "bad-output.jxb").exists(), "UTF-8")
    print("Native argv, exit status, streams, UTF-8, limits and exclusive publication checked")


def native_frontend(seed, out, host, stages, inputs):
    path = "compiler/main.jx"
    programs = native_build(out, host, stages, path, "parser")
    (out / "invalid-token.jx").write_text("const 甲 = 0x汉")
    (out / "nonprinting.jx").write_text("const 乙 = \x00")
    (out / "overflowing.jx").write_text("print(0x1_0000_0000)")
    for args, status in [(inputs, 0), (["invalid-token.jx", "nonprinting.jx", "overflowing.jx",
                                       "does-not-exist.jx", "bad-utf8"], 1)]:
        expected = run(out, [seed, "run", path, "--", *args], status)
        for exe in programs:
            require(run(out, [exe, *args], status) == expected, "native parser mismatch")
    print(f"Native parser matches the seed on {len(inputs)} source files and 5 diagnostics")


def native_failures(out, host, stages):
    for name, source, error in [
        ("emptyquote", 'import {quoteChar} from "std.unicode"\nprint(quoteChar(""))',
         b"expected a single Unicode scalar"),
        ("longquote", 'import {quoteChar} from "std.unicode"\nprint(quoteChar("a甲"))',
         b"expected a single Unicode scalar"),
        ("badexit", 'import {setExitCode} from "std.process"\nsetExitCode(256)',
         b"exit code must be in 0..255"),
        ("field", "class A(x)\nclass B(y)\nprint(B(1).x)", b"missing or uninitialized field"),
        ("method", "class A { run(n) => n }\nprint(A().run())", b"wrong argument count"),
        ("badorder", "class A { compareTo(other) => false }\nprint(A() < A())", b"type mismatch"),
        ("classarg", "class A\nclass B\nfn f(a:A)=>1\nprint(f(B()))", b"type mismatch"),
        ("nullarg", "fn f(n:i32=1)=>n\nprint(f(null))", b"type mismatch"),
        ("shift", "print(1 << 32)", b"shift count"),
        ("negative", "print(1 >>> -1)", b"shift count"),
        ("minrem", "print(-2147483648 % -1)", b"i32 overflow"),
        ("zero", "print(9 % 0)", b"remainder by zero"),
        ("negate", "let x = -2147483648\nprint(-x)", b"i32 overflow"),
        ("mul", "print(65536 * 65536)", b"i32 overflow"),
        ("minus", "print(-2147483648 - 1)", b"i32 overflow"),
        ("plus", "print(2147483647 + 1)", b"i32 overflow"),
        ("argtype", "fn f(x:i32)=>x\nprint(f('a'))", b"type mismatch"),
        ("rettype", "fn f():bool=>1\nprint(f())", b"type mismatch"),
        ("depth", "fn f(n:i32):i32 => n == 0 ? 0 : 1 + f(n-1)\nprint(f(500000))",
         b"native stack limit"),
        ("early", "fn f() => x\nprint(f())\nconst x = 42", b"uninitialized global"),
        ("below", "print([1][-1])", b"index out of bounds"),
        ("above", "const xs = [1]\nxs[1] = 2", b"index out of bounds"),
        ("pop", "const xs: i32[] = []\nprint(xs.pop())", b"pop from empty array"),
        ("arraytype", "fn f(xs:i32[])=>xs.length\nprint(f(1))", b"type mismatch"),
        ("arena", "const xs: i32[] = []\nfor i in 0..2000000 { xs.push(i) }",
         b"native arena exhausted"),
        ("byte", 'import {utf8ByteAt} from "std.unicode"\nprint(utf8ByteAt("甲",3))',
         b"byte index out of bounds"),
        ("character", 'print("甲🙂"[2])', b"index out of bounds"),
        ("reverse", 'print("ab".slice(2,1))', b"slice bounds out of range"),
        ("past", 'print("🙂".slice(0,2))', b"slice bounds out of range"),
        ("start", 'print("a".slice(-1,1))', b"slice bounds out of range"),
        ("ascii", 'import {codeAt} from "std.ascii"\nprint(codeAt("a甲",0))',
         b"expected an ASCII string"),
        ("textorder", 'print("a" < "b")', b"type mismatch"),
        ("joinlimit", 'let x="xx"\nfor i in 0..24 { x += x }', b"native arena exhausted"),
    ]:
        path = f"error-{name}.jx"
        (out / path).write_text(source)
        products = native_build(out, host, stages, path, name)
        results = [run(out, [exe], 1) for exe in products]
        require(len(set(results)) == 1 and results[0][0] == b"" and error in results[0][1],
                f"{name}: native runtime errors {results}")
        if name in ("shift", "negative", "minrem"):
            obj = out / f"{name}.jxb"
            run(out, [stages[0], path, obj])
            require(error in run(out, [host, "run", obj], 1)[1], f"{name}: bytecode")
    for source, error in [
        ("print(undefined)", b"'undefined' was removed, use null"),
        ("print(1 / 2)", b"operator /"),
        ("print(1.5)", b"requires i32"),
        ("print(-2147483649)", b"out of range"),
        ("print(2147483648)", b"out of range"),
        ("print('hi'.slice(0))", b"unsupported native method"),
        ("print(i64(10))", b"native call"),
    ]:
        (out / "unsupported-native.jx").write_text(source)
        for compiler in stages:
            dest = out / "rejected.jxe"
            _, err = run(out, [compiler, "unsupported-native.jx", dest, "--native"], 1)
            require(error in err and not dest.exists(), f"{source}: {err!r}")
    print("Native runtime failures and unsupported features checked")


def bootstrap(seed, out, native_only=False):
    out.mkdir()
    src = out / "compiler"
    src.mkdir()
    sources = sorted((ROOT / "compiler").glob("*.jx"))
    for path in sources:
        shutil.copyfile(path, src / path.name)
    native = native_generations(seed, out)
    if native_only:
        return
    (out / "examples/modules").mkdir(parents=True)
    for name in (*SAMPLES, "modules/lexer"):
        dest = Path(f"examples/{name}.jx")
        shutil.copyfile(ROOT / dest, out / dest)
    (out / "fixture.jx").write_text(FIXTURE)
    (out / "extra.jx").write_text(EXTRA)
    (out / "control.jx").write_text(CONTROL)
    (out / "boundaries.jx").write_text(BOUNDARIES)
    (out / "arrays.jx").write_text(ARRAYS)
    (out / "strings.jx").write_text(STRINGS)
    (out / "classes.jx").write_text(CLASSES)
    (out / "unicode-ops.jx").write_text(UNICODE)
    # Exceed the former 8192-instruction budget without adding deep expressions.
    (out / "large.jx").write_text("let x = 0\n" + "x += 1\n" * 2100 + "print(x)\n")
    (out / "labels.jx").write_text('export fn mark(i: i32): i32 { print("mark", i); return i }')
    (out / "dir").mkdir()
    host = out / "jxb"
    subprocess.run(["rustc", "--edition", "2024", "-Dwarnings", "-O", "-Cstrip=symbols",
                    "--target", "x86_64-unknown-linux-musl", "compiler/host/main.rs", "-o", host],
                   cwd=ROOT, check=True, timeout=120)

    run(out, [host, "link", "native1.jxe", "linked-native"])
    compare([out / "linked-native", native[0]])
    images, compilers = [], []
    driver = [seed, "run", DRIVER, "--"]
    for i in range(1, 4):
        image = out / f"stage{i}.jxb"
        compiler = out / f"stage{i}"
        require(run(out, [*driver, DRIVER, image]) == (b"", b""), "unexpected compiler output")
        run(out, [host, "link", image, compiler])
        images.append(image)
        compilers.append(compiler)
        driver = [compiler]
    image = compare(images)
    binary = compare(compilers)
    require(image.startswith(b"JXB1\n") and binary.startswith(b"\x7fELF"), "invalid images")
    print(f"Stage 1/2/3 identical: {len(image)} bytes JXB, {len(binary)} bytes ELF")
    print("ELF SHA-256", hashlib.sha256(binary).hexdigest())

    # The generated compilers run in the source-only fixture, with no PATH,
    # no seed compiler, no Rust sources and no Rust toolchain in that directory.
    stages = compilers[:2] + native[:2]
    for i, compiler in enumerate(native):
        path = out / f"native{i+1}.jxb"
        run(out, [compiler, DRIVER, path])
        require(path.read_bytes() == image, "native compiler changed JXB1")
    run(out, [compilers[1], DRIVER, "cross.jxe", "--native"])
    compare([out / "cross.jxe", out / "native1.jxe"])
    print("Native and bytecode compilers agree on both compiler images")

    def build(source, stem):
        files = []
        for i, compiler in enumerate(stages):
            path = out / f"{stem}-{i}.jxb"
            run(out, [compiler, source, path])
            files.append(path)
        compare(files)
        return files

    fixtures = ("extra", "control", "boundaries", "arrays", "strings", "classes", "large", "unicode-ops")
    programs = (*SAMPLES, *fixtures)
    for name in programs:
        path = f"{name}.jx" if name in fixtures else f"examples/{name}.jx"
        expected = run(out, [seed, "run", path])
        products = []
        for i, obj in enumerate(build(path, name)):
            exe = out / f"{name}-{i}"
            run(out, [host, "link", obj, exe])
            products.append(exe)
            require(run(out, [exe]) == expected, f"execution differs for {name}")
        compare(products)
        for exe in native_build(out, host, stages, path, name):
            require(run(out, [exe]) == expected, f"native execution differs for {name}")
    print(f"{len(programs)} JXB and {len(programs)} native executions match the seed")
    native_failures(out, host, stages)

    inputs = [f"compiler/{path.name}" for path in sources]
    native_services(seed, out, host, stages)
    native_frontend(seed, out, host, stages, inputs)
    (out / "ugly.jx").write_text("const   名=  1+2\nprint(名)\n")
    for name, arguments in [("main", inputs), ("fmt", ["ugly.jx"])]:
        source = f"compiler/{name}.jx"
        expected = run(out, [seed, "run", source, "--", *arguments])
        for obj in build(source, name):
            require(run(out, [host, "run", obj, *arguments]) == expected, f"tool mismatch: {name}")
    print(f"Frontend on {len(inputs)} compiler files and formatter output match the seed")

    for name, (source, reason) in ERRORS.items():
        filename = f"{name}.jx"
        (out / filename).write_text(source)
        dest = out / "invalid.jxb"
        errors = []
        for compiler in stages:
            stdout, stderr = run(out, [compiler, filename, dest], 1)
            require(not stdout and reason.encode() in stderr and not dest.exists(),
                    f"{name}: unexpected diagnostics {stdout!r} {stderr!r}")
            errors.append(stderr)
        require(len(set(errors)) == 1, f"diagnostics differ for {name}")
    print(f"{len(ERRORS)} matching compilation errors without publication")

    for name, source, reason in [
        ("overflow", "print(2147483647 + 1)", b"i32 overflow"),
        ("index", "print([1][1])", b"invalid index"),
        ("badarg", "fn f(x:i32)=>x\nprint(f('a'))", b"expected i32"),
        ("badret", "fn f():bool=>1\nprint(f())", b"expected bool"),
    ]:
        path = f"{name}.jx"
        (out / path).write_text(source)
        errors = [run(out, [host, "run", obj], 1) for obj in build(path, name)]
        require(len(set(errors)) == 1 and reason in errors[0][1], name)
    print("4 matching runtime errors")

    for body, reason in [
        ("undefined\nret", b"invalid instruction"),
        ("jump 42\nret", b"invalid jump"),
        ("drop\nret", b"stack underflow"),
        ("true\nunless 3\ntrue\njump 3\nnull\nret", b"inconsistent stack"),
        ("call missing 0\nret", b"unknown function"),
    ]:
        malformed = out / "malformed.jxb"
        malformed.write_text("JXB1\nfn entry 0 0\n" + body + "\n")
        bad_output = out / "malformed"
        _, err = run(out, [host, "link", malformed, bad_output], 1)
        require(reason in err and not bad_output.exists(), f"bad image {err!r}")
    existing = out / "occupied"
    existing.write_bytes(b"old")
    for compiler in stages:
        _, err = run(out, [compiler, DRIVER, existing], 1)
        require(b"AlreadyExists" in err, "did not reject existing file")
    run(out, [host, "link", images[0], existing], 1)
    obj = out / "answer-0.jxe"
    run(out, [host, "link", obj, existing], 1)
    run(out, [host, "run", obj], 1)
    raw = obj.read_bytes()
    for bad in [raw[:-2] + b"\n", raw[:-3] + b"zz\n", raw[:-3] + b"\n",
                raw.replace(b"7f454c46", b"00000000", 1),
                raw.replace(b"51e5746406000000", b"51e5746407000000", 1)]:
        (out / "malformed.jxe").write_bytes(bad)
        _, err = run(out, [host, "link", "malformed.jxe", "malformed"], 1)
        require(b"invalid native" in err and not (out / "malformed").exists(), str(err))
    require(existing.read_bytes() == b"old", "overwrote an existing file")
    require(not list(out.glob(".jx*-*")), "leaked temporary file")
    print("Invalid bytecode, malformed native images and existing destinations rejected")

    # A changed compiler must actually change the behavior of its products.
    # A launcher replaying the original seed would fail this test.
    original = (out / DRIVER).read_text()
    anchor = 'lines.push("null\\nret\\n")'
    require(original.count(anchor) == 1, "missing final return")
    changed = original.replace(anchor, 'lines.push("text rebuilt\\nprint 1\\nnull\\nret\\n")')
    (src / "changed.jx").write_text(changed)
    run(out, [stages[1], "compiler/changed.jx", "changed.jxb"])
    run(out, [host, "link", "changed.jxb", "changed"])
    run(out, [out / "changed", "examples/answer.jx", "changed-answer.jxb"])
    stdout, _ = run(out, [host, "run", "changed-answer.jxb"])
    require(stdout == b"JX 42\nrebuilt\n", f"changed backend ignored: {stdout!r}")
    mutated = native_build(out, host, [native[1]], "compiler/changed.jx", "mutated")
    changed = native_build(out, host, [out / "changed", *mutated], "examples/answer.jx", "rebuilt")
    for exe in changed:
        require(run(out, [exe]) == (stdout, b""), "native backend ignored change")
    print("Modified JX compiler changes the generated program")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seed", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path, help="new output directory")
    parser.add_argument("--native-only", action="store_true",
                        help="rebuild three native generations without rustc or jxb")
    args = parser.parse_args()
    bootstrap(args.seed.resolve(strict=True), args.out.resolve(), args.native_only)
