"""Compare observable JX event traces with a small independent Python model."""
import argparse
from collections import Counter, defaultdict
from itertools import combinations_with_replacement, product, zip_longest
from pathlib import Path
from string import Template
import subprocess
import sys
from tempfile import TemporaryDirectory


PROGRAM = Template('''const data:i32[] = $values
const alias = data
fn target():i32[] { print("target",data); return alias }
fn index():i32 { print("index",$index); return $index }
fn rhs():i32 {
    alias[0] += 10
    print("rhs",data)
    $effect
    return 7
}
fn run():i32 {
    defer print("leave",data)
    try {
        defer print("early",alias)
        errdefer print("error",data)
        defer print("late",alias)
        target()[index()] $op rhs()
        print("write",data)
    } catch(e) {
        print("caught",e,alias)
        alias[0] += 100
        defer print("handled",data)
    }
    print("after",data)
    return data[0]
}
print("result",run())
''')
EFFECTS = {"keep": "", "grow": "alias.push(9)", "shrink": "alias.pop()",
           "throw": 'throw "rhs failure"'}

BORROWS = '''fn touch(a:i32[],b:i32[],i:i32,j:i32,k:i32,m:i32) {
    const p=&a[i..j]
    const q=&b[k..m]
    if p.length>0 {raw p[0]+=1}
    print("ok",p.length,q.length)
}
const a:i32[]=[0,0,0,0]
const b:i32[]=[0,0,0,0]
for i in 0..5 {
    for j in i..5 {
        for k in 0..5 {
            for m in k..5 {
                try {touch(a,a,i,j,k,m)} catch(e) {print(e)}
                try {touch(a,b,i,j,k,m)} catch(e) {print(e)}
            }
        }
    }
}
print(a,b)
'''
CONFLICT = "borrow conflict: element read conflicts with exclusive write borrow of 'a' at 2:13"

FLOW = Template('''fn work(a:i32[],b:i32[]) {
    const p=&a[$span]
    $body
}
const a:i32[]=[1,2,3]
const b:i32[]=[1,2,3]
try {work(a,a)} catch(e) {print(e)}
print(a,b)
try {work(b,a)} catch(e) {print(e)}
print(a,b)
''')
RESIZE_CONFLICT = "borrow conflict: array resize conflicts with shared read borrow of 'a' at 2:13"

# Each path describes the observable operations before alias checks. A guarded
# resize has a possible later read, even if a branch skips it on this run.
FLOW_PATHS = [
    ("for i in 1..2 {USE;CHANGE}", "read resize"),
    ("for i in 0..2 {USE;CHANGE}", "read guarded read guarded"),
    ("for i in 0..3 {USE;CHANGE;break}", "read resize"),
    ("for i in 0..2 {USE;if i==0 {CHANGE;continue}}", "read guarded read"),
    ("for i in 0..2 {if i==0 {USE;continue} CHANGE;break}", "read resize"),
    ("for i in 0..2 {if i==0 {USE;continue} CHANGE}", "read guarded"),
    ("let i=0;while i<2 {i++;USE;CHANGE}", "read guarded read guarded"),
    ("let i=0;do {i++;USE;CHANGE} while (i<2)", "read guarded read guarded"),
    ("for(let i=0;i<2;i++) {USE;CHANGE}", "read guarded read guarded"),
    ("if a.length==3 {USE;CHANGE} else {CHANGE}", "read resize"),
    ("if a.length==3 {CHANGE;return} USE", "resize"),
    ("CHANGE;USE", "guarded read"),
    ("USE;CHANGE", "read resize"),
    ("for i in 0..2 {for j in 0..2 {USE;CHANGE;break}}", "read guarded read guarded"),
]


def flow_cases():
    # In both calls the resize target is the first array. Only the first call
    # borrows that same storage. The other array stays at its initial length.
    loans = [("0", "raw p[0]", 1), ("0..2", "p.length", 2), ("1..1", "p.length", 0)]
    for (span, read, value), change, (body, path) in product(loans, ("push(5)", "pop()"), FLOW_PATHS):
        body = body.replace("USE", f"print({read})").replace("CHANGE", f"print(b.{change})")
        a, b = [1, 2, 3], [1, 2, 3]
        lines = []
        for owner in (a, b):
            for action in path.split():
                if action == "read":
                    lines.append(str(value))
                elif action == "guarded" and owner is a:
                    lines.append(RESIZE_CONFLICT)
                    break
                elif change == "pop()":
                    lines.append(str(a.pop()))
                else:
                    a.append(5)
                    lines.append(str(len(a)))
            lines.append(f"{a} {b}")
        yield f"&a[{span}] {body}", FLOW.substitute(span=span, body=body), lines


def reference(values, index, op, effect):
    a = values.copy()
    lines = [f"target {a}", f"index {index}"]
    error = "index out of bounds"
    # Compound writes read the old value before the RHS. Both forms must
    # check the actual length at the store, after any mutation via the alias.
    if op == "=" or 0 <= index < len(a):
        old = a[index] if op == "+=" else 0
        a[0] += 10
        lines.append(f"rhs {a}")
        if effect == "grow":
            a.append(9)
        if effect == "shrink":
            a.pop()
        if effect == "throw":
            error = "rhs failure"
        elif 0 <= index < len(a):
            a[index] = old + 7
            lines.append(f"write {a}")
            error = None
    lines.append(f"late {a}")
    if error:
        lines.append(f"error {a}")
    lines.append(f"early {a}")
    if error:
        lines.append(f"caught {error} {a}")
        a[0] += 100
        lines.append(f"handled {a}")
    lines.extend([f"after {a}", f"leave {a}", f"result {a[0]}"])
    return lines


def cases():
    for n in (2, 4):
        values = list(range(1, n + 1))
        for index, op, effect in product((-1, 0, n - 1, n), ("=", "+="), EFFECTS):
            source = PROGRAM.substitute(values=values, index=index, op=op, effect=EFFECTS[effect])
            case = f"n={n} index={index} op={op} rhs={effect}"
            yield case, source, reference(values, index, op, effect)


def observe(tools, cwd):
    def invoke(*args, build=False):
        p = subprocess.run(args, cwd=cwd, env={}, stdin=subprocess.DEVNULL,
                           capture_output=True, timeout=10)
        if build and (p.returncode or p.stderr):
            raise RuntimeError(f"{args} failed ({p.returncode}): {p.stdout!r} {p.stderr!r}")
        return p.returncode, p.stdout, p.stderr

    yield "VM", invoke(tools.jx, "run", "case.jx")
    invoke(tools.jx, "build", "case.jx", "-o", "app", build=True)
    yield "ELF", invoke("./app")
    if tools.jxc:
        invoke(tools.jxc, "case.jx", "case.jxb", build=True)
        yield "JXB", invoke(tools.jxb, "run", "case.jxb")
        invoke(tools.jxc, "case.jx", "case.jxe", "--native", build=True)
        invoke(tools.jxb, "link", "case.jxe", "native", build=True)
        yield "native", invoke("./native")


def output(lines):
    return 0, ("\n".join(lines) + "\n").encode(), b""


def final_only(observation):
    status, stdout, _ = observation
    return status, stdout.splitlines()[-1:]


def controls(lines):
    # Artificial changes to the model trace, independent of compiler results.
    yield "missing index", lines[:1] + lines[2:]
    yield "duplicate target", lines[:1] + lines
    changed = lines.copy()
    late, early = [i for i, s in enumerate(lines) if s.startswith(("late ", "early "))]
    changed[late], changed[early] = changed[early], changed[late]
    yield "swapped defers", changed


def borrow_reference():
    a, b = [0] * 4, [0] * 4
    spans = list(combinations_with_replacement(range(len(a) + 1), 2))
    for (i, j), (k, m), other in product(spans, spans, (a, b)):
        case = f"a[{i}..{j}], {'a' if other is a else 'b'}[{k}..{m}]"
        if other is a and max(i, k) < min(j, m):
            yield case, CONFLICT
        else:
            if i < j:
                a[i] += 1
            yield case, f"ok {j - i} {m - k}"
    yield "final arrays", f"{a} {b}"


def check_borrows(tools):
    labels, lines = zip(*borrow_reference())
    calls, conflicts = len(lines) - 1, lines.count(CONFLICT)
    if (calls, conflicts) != (450, 70):
        raise RuntimeError(f"unexpected borrow coverage: {calls}, {conflicts}")
    return check_borrow_output(tools, BORROWS, labels, lines,
                               f"{calls} borrow calls, {conflicts} conflicts, final {lines[-1]}")


PAIRS = '''export struct Pair {x:i32,y:i32}
export fn left(a:Pair)=>&a.x
'''


def check_fields(tools):
    source = ['import {Pair as A,left} from "./pairs"', 'import {Pair as B} from "./pairs.jx"']
    operations = {
        "field read": "print(b.{field})",
        "field write": "b.{field}=7",
        "read borrow": "const q=&b.{field};print(raw q[0])",
        "write borrow": "const q=&b.{field};raw q[0]=7",
    }
    rows = []
    calls = conflicts = 0
    for field, exclusive, action in product("xy", (False, True), operations):
        name = f"touch{calls}"
        pos = f"{len(source) + 2}:13"
        source.extend([f"fn {name}(a:A,b:B) {{", "    const p=left(a)",
                       "    " + operations[action].format(field=field),
                       "    raw p[0]++" if exclusive else "    print(raw p[0])", "}"])
        for same in (False, True):
            calls += 1
            owner = "a" if same else "B{x:1,y:2}"
            source.extend(["{", "    const a=A{x:1,y:2}", f"    const b:B={owner}",
                           f"    try {{{name}(a,b)}} catch(e) {{print(e)}}",
                           "    print(a.x,a.y,b.x,b.y)", "}"])
            a = {"x": 1, "y": 2}
            b = a if same else a.copy()
            writes = "write" in action
            mode = "exclusive write" if exclusive else "shared read"
            case = f"{name} same={same} {mode} a.x, {action} b.{field}"
            if b is a and field == "x" and (exclusive or writes):
                conflicts += 1
                rows.append((case, f"borrow conflict: {action} conflicts with {mode} borrow of 'a.x' at {pos}"))
            else:
                if writes:
                    b[field] = 7
                else:
                    rows.append((case, str(b[field])))
                if exclusive:
                    a["x"] += 1
                else:
                    rows.append((case, str(a["x"])))
            rows.append((case, f"{a['x']} {a['y']} {b['x']} {b['y']}"))
    if (calls, conflicts) != (32, 6):
        raise RuntimeError(f"unexpected field coverage: {calls}, {conflicts}")
    labels, lines = zip(*rows)
    return check_borrow_output(tools, "\n".join(source) + "\n", labels, lines,
                               f"{calls} field alias calls, {conflicts} conflicts", PAIRS)


SLOT_PROGRAM = '''fn unused(x) {
    try {const p=&x;print("admitted")} catch(e) {print("blocked",e)}
    print("after",x)
}
fn store(x,value) {
    try {
        const p=&x
        print("before",raw p[0])
        raw p[0]=value
        print("stored",raw p[0])
    } catch(e) {print("blocked",e)}
    print("after",x)
}
'''


# Distinct literals expose dropped writes and reversed branches. For null,
# the branch marker is the only observable difference.
DYNAMIC_VALUES = {
    "i32": ("7", "11"), "i64": ("4294967296", "4294967297"),
    "f64": ("1.25", "2.5"), "bool": ("false", "true"),
    "text": ('"old"', '"new"'), "null": ("null", "null"),
    "array": ("[1]", "[2]"), "object": ("{n: 3}", "{n: 4}"),
}

CHOICE_PROGRAM = Template('''fn id(x)=>x
fn mark(side,x) {print(side);return x}
fn choose(flag:bool) {
    if flag {return $left}
    return $right
}
fn test(flag:bool) {
    let local=flag ? $left : $right
    const arg=id(flag ? mark("left",$left) : mark("right",$right))
    print(local,choose(flag),arg)
}
test(true)
test(false)
''')


def choice_cases():
    for first, second in product(DYNAMIC_VALUES, repeat=2):
        left, right = DYNAMIC_VALUES[first][0], DYNAMIC_VALUES[second][1]
        source = CHOICE_PROGRAM.substitute(left=left, right=right)
        lines = []
        for side, literal in (("left", left), ("right", right)):
            lines.extend((side, " ".join([literal.strip('"')] * 3)))
        yield f"{first} / {second}", source, lines


REASSIGN_PROGRAM = Template('''let global=$left
const original=global
global=$right
print("global",original,global)
fn branch(x,flag:bool) {
    const before=x
    if flag {x=$right}
    print("branch",flag,before,x)
}
fn cycle(count:i32) {
    let x=$left
    const start=x
    for i in 0..count {
        const old=x
        if i%2==0 {x=$right} else {x=$left}
        print("step",i,old,x)
    }
    print("end",count,start,x)
}
branch(original,false)
branch(original,true)
cycle(0)
cycle(3)
print("final",original,global)
''')


def reassign_cases():
    for first, second in product(DYNAMIC_VALUES, repeat=2):
        left, right = DYNAMIC_VALUES[first][0], DYNAMIC_VALUES[second][1]
        source = REASSIGN_PROGRAM.substitute(left=left, right=right)
        old, new = left.strip('"'), right.strip('"')
        lines = [f"global {old} {new}", f"branch false {old} {old}",
                 f"branch true {old} {new}", f"end 0 {old} {old}"]
        current = old
        for i, value in enumerate((new, old, new)):
            lines.append(f"step {i} {current} {value}")
            current = value
        lines.extend((f"end 3 {old} {current}", f"final {old} {new}"))
        yield f"{first} -> {second}", source, lines


ARRAY_PROGRAM = Template('''fn mark(side,x) {print(side,x);return x}
fn pair(x,y)=>[mark("left",x),mark("right",y)]
let items=null
items=pair($left,$right)
const alias=items
for value,i in items {print(i,value)}
const saved=items[0]
alias[0]=items[1]
items[1]=saved
print("swapped",alias,items[0],items[1])
''')


def array_cases():
    for first, second in product(DYNAMIC_VALUES, repeat=2):
        left, right = DYNAMIC_VALUES[first][0], DYNAMIC_VALUES[second][1]
        source = ARRAY_PROGRAM.substitute(left=left, right=right)
        a, b = left.strip('"'), right.strip('"')
        lines = [f"left {a}", f"right {b}", f"0 {a}", f"1 {b}",
                 f"swapped [{b}, {a}] {b} {a}"]
        yield f"[{first}, {second}]", source, lines


PATTERN_PROGRAM = Template('''fn read(x) {print("read",x);return x}
fn show([a,b],copy=b) {print("parameter",a,b,copy)}
fn unpack(n:i32) {
    let value="ab"
    if n==1 {value=[$left]}
    if n==2 {value=[$left,$right,0]}
    let other="saved"
    try {
        const [first,second]=read(value)
        print("declared",first,second)
        show(value)
    } catch(e) {print("read error",e)}
    try {[value,other]=value} catch(e) {print("write error",e)}
    print("after",value,other)
}
for n in 0..3 {unpack(n)}
''')


def pattern_cases():
    for first, second in product(DYNAMIC_VALUES, repeat=2):
        left, right = DYNAMIC_VALUES[first][0], DYNAMIC_VALUES[second][1]
        source = PATTERN_PROGRAM.substitute(left=left, right=right)
        a, b = left.strip('"'), right.strip('"')
        lines = []
        for value, error in (("ab", "array destructuring requires an array"),
                             (f"[{a}]", "index out of bounds")):
            lines.extend((f"read {value}", f"read error {error}",
                          f"write error {error}", f"after {value} saved"))
        lines.extend((f"read [{a}, {b}, 0]", f"declared {a} {b}",
                      f"parameter {a} {b} {b}", f"after {a} {b}"))
        yield f"unpack [{first}, {second}]", source, lines


NESTED_PROGRAM = Template('''fn read(v) {print("read");return v}
fn show({items:[first,{value:last}]},copy=first) {print("param",first,last,copy)}
const source={items:[$left,{value:$right}]}
const {items:[a,{value:b,missing}]}=read(source)
print("decl",a,b,missing)
show(source)
let x="x"
let y="y"
try {({items:[x,{value:[y]}]}={items:[a,{value:[]}]})} catch(e) {print("short",e,x,y)}
try {({items:[x,{}]}={items:[b,"ab"]})} catch(e) {print("wrong",e,x,y)}
({items:[x,{value:y}]}=source)
print("assigned",x,y)
for {items:[left,{value:right}]} in [source] {print("loop",left,right)}
''')


OPTION_PROGRAM = Template('''fn fallback(label,v) {print(label);return v}
fn show({items:[first=fallback("item",$left),...tail],old:x=fallback("key",$right),...rest}) {
    print(first,x,tail.length,rest.saved,JSON.has(rest,"old"),JSON.has(rest,"items"))
    if tail.length > 0 {print(tail[0])}
}
show({items:[$left,$right],old:$right,saved:$left})
show({items:[],saved:$right})
''')


SPREAD_PROGRAM = Template('''const row={v:$left,other:$right}
fn change() {print("change");row.v=$right;return row.v}
const first={...row,mid:change()}
const combined={...first,...row,last:first.v}
const list=[...[first.v],...[],combined.other,...[combined.v,combined.last]]
print(first.v,first.mid,combined.v,combined.last)
print(list.length,list[0],list[1],list[2],list[3])
''')


def spread_cases():
    for first, second in product(DYNAMIC_VALUES, repeat=2):
        left, right = DYNAMIC_VALUES[first][0], DYNAMIC_VALUES[second][1]
        source = SPREAD_PROGRAM.substitute(left=left, right=right)
        a, b = left.strip('"'), right.strip('"')
        yield f"spread {first} / {second}", source, [
            "change", f"{a} {b} {b} {a}", f"4 {a} {b} {b} {a}"]


VARIADIC_PROGRAM = Template('''fn pair(a,b=7) {print(a,b)}
fn show(head,...tail) {print(head,tail.length,tail[0],tail[1])}
const xs=[$left,$right]
fn replace() {print("replace");xs[0]=$right;return xs[0]}
pair(...[$left])
pair(...xs)
show(...xs,replace())
pair(...[],...xs)
''')


def variadic_cases():
    for first, second in product(DYNAMIC_VALUES, repeat=2):
        left, right = DYNAMIC_VALUES[first][0], DYNAMIC_VALUES[second][1]
        source = VARIADIC_PROGRAM.substitute(left=left, right=right)
        a, b = left.strip('"'), right.strip('"')
        yield f"variadic {first} / {second}", source, [
            f"{a} 7", f"{a} {b}", "replace", f"{a} 2 {b} {b}", f"{b} {b}"]


NULLISH_PROGRAM = Template('''fn mark(x) {print("fallback");return x}
fn key() {print("key");return 0}
fn read(value) {print("read");return value}
const row={v:$left,xs:[$right]}
const empty=JSON.parse("null")
print(read(row)?.v ?? mark($right))
print(read(empty)?.xs[key()] ?? mark($left))
print(row?.xs?.[key()] ?? mark($left))
print(empty?.[key()] ?? row?.missing ?? $right)
''')


LOGIC_PROGRAM = Template('''fn mark(label, v) {print(label);return v}
const row={v:$left}
const xs=[$right,null]
row.v ??= mark("field", $right)
xs[mark("index",0)] ??= mark("item", $left)
let local=$left
local ??= mark("local", $right)
print(row.v, xs[0], local)
const present=row.v != null && mark("test", xs[0] != null)
print(present || mark("empty", false))
''')


def nullable_cases():
    scalars = {
        "i32": ("0", "-7", "42"),
        "i64": ("0", "4294967296", "9000000000"),
        "f64": ("0.0", "-0.5", "2.25"),
        "string": ('""', '"甲"', '"default"'),
        "bool": ("false", "true", "true"),
    }
    for ty, (zero, other, default) in scalars.items():
        for value, enabled in product(("null", zero, other), ("false", "true")):
            chosen = default if value == "null" else value
            text = chosen.strip('"')
            if text == "0.0":
                text = "0"
            source = f'''fn choose(x:?{ty},fallback:{ty}):{ty} {{
    if x!=null {{return x}}
    return fallback
}}
fn check(x:?{ty},fallback:{ty},enabled:?bool) {{
    print(choose(x,fallback),x==null)
    x ??= fallback
    enabled ??= false
    enabled &&= x!=null
    print(x,enabled)
    enabled ||= true
    print(enabled)
}}
check({value},{default},{enabled})
'''
            missing = "true" if value == "null" else "false"
            yield f"nullable {ty} / {value} / {enabled}", source, [
                f"{text} {missing}", f"{text} {enabled}", "true"]


def logic_cases():
    for first, second in product(DYNAMIC_VALUES, repeat=2):
        left, right = DYNAMIC_VALUES[first][0], DYNAMIC_VALUES[second][1]
        a, b = left.strip('"'), right.strip('"')
        events = []
        if first == "null":
            events.append("field")
        events.append("index")
        if second == "null":
            events.append("item")
        if first == "null":
            events.append("local")
        x = b if first == "null" else a
        y = a if second == "null" else b
        events.append(f"{x} {y} {x}")
        events.extend(["empty", "false"] if first == second == "null" else ["test", "true"])
        source = LOGIC_PROGRAM.substitute(left=left, right=right)
        yield f"logical operators {first} / {second}", source, events


def nullish_cases():
    for first, second in product(DYNAMIC_VALUES, repeat=2):
        left, right = DYNAMIC_VALUES[first][0], DYNAMIC_VALUES[second][1]
        a, b = left.strip('"'), right.strip('"')
        events = ["read"]
        events.extend(["fallback", b] if first == "null" else [a])
        events.extend(["read", "fallback", a, "key"])
        events.extend(["fallback", a] if second == "null" else [b])
        events.append(b)
        source = NULLISH_PROGRAM.substitute(left=left, right=right)
        yield f"nullish {first} / {second}", source, events


def option_cases():
    for first, second in product(DYNAMIC_VALUES, repeat=2):
        left, right = DYNAMIC_VALUES[first][0], DYNAMIC_VALUES[second][1]
        source = OPTION_PROGRAM.substitute(left=left, right=right)
        a, b = left.strip('"'), right.strip('"')
        lines = [f"{a} {b} 1 {a} false false", b, "item", "key",
                 f"{a} {b} 0 {b} false false"]
        yield f"defaults and rest {first} / {second}", source, lines


def nested_cases():
    for first, second in product(DYNAMIC_VALUES, repeat=2):
        left, right = DYNAMIC_VALUES[first][0], DYNAMIC_VALUES[second][1]
        source = NESTED_PROGRAM.substitute(left=left, right=right)
        a, b = left.strip('"'), right.strip('"')
        lines = ["read", f"decl {a} {b} null", f"param {a} {b} {a}",
                 "short index out of bounds x y",
                 "wrong object destructuring requires an object or struct x y",
                 f"assigned {a} {b}", f"loop {a} {b}"]
        yield f"nested {first} / {second}", source, lines


def check_slots(tools):
    values = DYNAMIC_VALUES
    scalars = {"i32", "i64", "f64", "bool", "text"}
    blocked = "blocked slot borrow requires a scalar value; use &array[index] for elements"
    direct = [SLOT_PROGRAM]
    properties = [SLOT_PROGRAM, "fn checkUnused(arg) {unused(arg.x)}",
                  "fn checkStore(arg) {store(arg.x,arg.v)}"]
    rows = []
    for kind, (initial, _) in values.items():
        direct.append(f"unused({initial})")
        properties.append(f"checkUnused({{x:{initial}}})")
        case = f"unused {kind}"
        rows.append((case, "admitted" if kind in scalars else blocked))
        rows.append((case, "after " + initial.strip('"')))

    outcomes = Counter()
    for start, target in product(values, repeat=2):
        initial, value = values[start][0], values[target][1]
        direct.append(f"store({initial},{value})")
        properties.append(f"checkStore({{x:{initial},v:{value}}})")
        case = f"{start} -> {target}"
        final = initial.strip('"')
        if start not in scalars:
            outcomes["creation"] += 1
            rows.append((case, blocked))
        else:
            rows.append((case, "before " + final))
            if target not in scalars:
                outcomes["write"] += 1
                rows.append((case, blocked))
            else:
                outcomes["success"] += 1
                final = value.strip('"')
                rows.append((case, "stored " + final))
        rows.append((case, "after " + final))
    if outcomes != {"creation": 24, "write": 15, "success": 25}:
        raise RuntimeError(f"unexpected dynamic slot coverage: {outcomes}")
    labels, lines = zip(*rows)
    summary = ("8 unused borrows, 64 slot cases: 24 creation failures, "
               "15 write failures, 25 successful stores")
    passed = True
    for mode, source in (("direct arguments", direct), ("object properties", properties)):
        cases = [f"{mode}: {label}" for label in labels]
        passed &= check_borrow_output(tools, "\n".join(source) + "\n", cases, lines,
                                      f"{mode}, {summary}")
    return passed


def check_borrow_output(tools, source, labels, lines, summary, pairs=None):
    expected = output(lines)
    passed = True
    with TemporaryDirectory() as cwd:
        (Path(cwd) / "case.jx").write_text(source)
        if pairs is not None:
            (Path(cwd) / "pairs.jx").write_text(pairs)
        for engine, actual in observe(tools, cwd):
            if actual == expected:
                print(f"{engine}: {summary}")
                continue
            passed = False
            print(f"{engine} borrow mismatch: status {actual[0]}, stderr {actual[2]!r}", file=sys.stderr)
            for case, want, got in zip_longest(labels, expected[1].splitlines(True),
                                               actual[1].splitlines(True)):
                if want != got:
                    print(f"{case or 'extra output'}: expected {want!r}, got {got!r}", file=sys.stderr)
                    break
    return passed


def check_traces(tools, programs, label, synthetic=None):
    failed, totals, missed = defaultdict(list), Counter(), Counter()
    for case, source, lines in programs:
        expected = output(lines)
        for name, changed in (synthetic(lines) if synthetic else ()):
            altered = output(changed)
            if expected == altered or final_only(expected) != final_only(altered):
                raise RuntimeError(f"invalid synthetic control: {name}")
            missed[name] += 1
        with TemporaryDirectory() as cwd:
            (Path(cwd) / "case.jx").write_text(source)
            try:
                for engine, actual in observe(tools, cwd):
                    totals[engine] += 1
                    if actual != expected:
                        if not failed[engine]:
                            print(f"{engine} mismatch: {case}\n{source}"
                                  f"expected {expected!r}\ngot {actual!r}",
                                  file=sys.stderr)
                        failed[engine].append(case)
            except (OSError, RuntimeError, subprocess.TimeoutExpired) as e:
                sys.exit(f"{case}\n{source}{e}")
    for engine, count in totals.items():
        errors = failed.get(engine, [])
        print(f"{engine}: {count - len(errors)}/{count} {label} matched")
        if errors:
            print(f"{engine} failed: " + "; ".join(errors), file=sys.stderr)
    if missed:
        print("Synthetic controls missed by result + exit code but detected by full traces:", dict(missed))
    return not failed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("jx", type=Path, help="production CLI for VM and default ELF")
    parser.add_argument("--jxc", type=Path, help="self-hosted compiler")
    parser.add_argument("--jxb", type=Path, help="JXB runtime and native linker")
    parser.add_argument("--choices", action="store_true",
                        help="also check both branches of 64 ordered type pairs in locals, returns and arguments")
    parser.add_argument("--reassign", action="store_true",
                        help="also check 64 ordered type pairs across assignments, branches and loop iterations")
    parser.add_argument("--mixed-arrays", action="store_true",
                        help="also check 64 ordered type pairs in array literals, iteration and aliased writes")
    parser.add_argument("--array-patterns", action="store_true",
                        help="also check 64 ordered type pairs in declarations, parameters and destructuring writes")
    parser.add_argument("--nullable", action="store_true",
                        help="also check nullable scalar guards and logical assignments")
    parser.add_argument("--logic", action="store_true",
                        help="also check 64 type pairs with lazy boolean operations and nullish assignments")
    parser.add_argument("--nullish", action="store_true",
                        help="also check 64 type pairs with optional chains and nullish fallbacks")
    parser.add_argument("--variadic", action="store_true",
                        help="also check 64 type pairs in calls with spreads, defaults and rest")
    parser.add_argument("--spread", action="store_true",
                        help="also check 64 type pairs in array and object spreads with intervening writes")
    parser.add_argument("--pattern-options", action="store_true",
                        help="also check 64 type pairs with present and missing items and keys")
    parser.add_argument("--nested-patterns", action="store_true",
                        help="also check 64 nested array and object patterns with errors and ordered writes")
    parser.add_argument("--borrows", action="store_true",
                        help="also check 450 range calls, 32 field alias calls, 84 borrow control-flow "
                             "traces and 72 dynamic slot cases each for direct arguments and object properties")
    tools = parser.parse_args()
    if bool(tools.jxc) != bool(tools.jxb):
        parser.error("supply --jxc and --jxb together")
    for name, path in vars(tools).items():
        if isinstance(path, Path):
            setattr(tools, name, path.resolve(strict=True))
    passed = check_traces(tools, cases(), "complete traces", controls)
    if tools.choices:
        passed &= check_traces(tools, choice_cases(), "conditional type pairs")
    if tools.reassign:
        passed &= check_traces(tools, reassign_cases(), "reassignment type pairs")
    if tools.mixed_arrays:
        passed &= check_traces(tools, array_cases(), "array element type pairs")
    if tools.array_patterns:
        passed &= check_traces(tools, pattern_cases(), "dynamic array pattern pairs")
    if tools.nullable:
        passed &= check_traces(tools, nullable_cases(), "nullable scalar traces")
    if tools.logic:
        passed &= check_traces(tools, logic_cases(), "logical and nullish assignment pairs")
    if tools.nullish:
        passed &= check_traces(tools, nullish_cases(), "nullish expression pairs")
    if tools.variadic:
        passed &= check_traces(tools, variadic_cases(), "variadic call pairs")
    if tools.spread:
        passed &= check_traces(tools, spread_cases(), "literal spread pairs")
    if tools.pattern_options:
        passed &= check_traces(tools, option_cases(), "destructuring defaults and rest")
    if tools.nested_patterns:
        passed &= check_traces(tools, nested_cases(), "nested pattern pairs")
    if tools.borrows:
        passed &= check_borrows(tools)
        passed &= check_fields(tools)
        passed &= check_slots(tools)
        flows = list(flow_cases())
        if len(flows) != 84 or len({source for _, source, _ in flows}) != 84:
            raise RuntimeError("expected 84 distinct borrow control-flow programs")
        passed &= check_traces(tools, flows, "borrow control-flow traces")
    return int(not passed)


if __name__ == "__main__":
    sys.exit(main())
