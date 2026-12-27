"""Differential oracle: run seeded static-subset programs on every backend and compare with the VM.

The VM is the executable reference. Each generated program is run by the VM
and by every available backend. Exit status, stdout and the normalized error
must agree. A backend may reject a program at compile time ("rejected"), but
it may never produce a different result silently. Timeouts, signals and
resource failures are reported separately from real differences. Mismatches
are shrunk to a smaller program with the same divergence and written out.

With --corpus, existing programs (for example examples/) are compared instead
of generated ones. Each run uses a fresh copy of the program's directory, so
imports and data files resolve and writes do not leak between runs. A program
whose two VM runs disagree (clocks, randomness, scheduling) is reported as
"unstable" and not compared.
"""
import argparse
from dataclasses import dataclass, field
import json
import os
from pathlib import Path
import random
import re
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
JX = ROOT / "target/x86_64-unknown-linux-musl/release/jx"
TIMEOUT = 10
# Build failures that mean "this backend does not support the program".
REJECTIONS = ("unsupported", "strict AOT", "cannot infer", "requires", "require the ", "not supported", "exceeds",
              "print individual fields or elements", "runtime service unavailable", "C backend: no support")
RESOURCE = ("Cannot allocate memory", "mapping failed", "Resource temporarily unavailable", "scratch capacity")
EDGES = [0, 1, -1, 2, 3, 7, 31, 32, 100, -100, 2147483647, -2147483647, 65535, 46341]


# ---------------------------------------------------------------- programs

@dataclass
class Node:
    """One statement. A block renders head, body, optional alternate block, tail."""
    head: str
    body: list = None
    alt: list = None
    alt_head: str = "} else {"

    def render(self, out, depth):
        pad = "    " * depth
        out.append(pad + self.head)
        if self.body is None:
            return
        for child in self.body:
            child.render(out, depth + 1)
        if self.alt is not None:
            out.append(pad + self.alt_head)
            for child in self.alt:
                child.render(out, depth + 1)
        out.append(pad + "}")


@dataclass
class Program:
    functions: list
    main: list

    def render(self):
        out = []
        for node in self.functions + self.main:
            node.render(out, 0)
        return "\n".join(out) + "\n"

    def paths(self):
        """Every statement as (container, index), parents before children."""
        found = []

        def walk(container):
            for i, node in enumerate(container):
                found.append((container, i))
                for inner in (node.body, node.alt):
                    if inner is not None:
                        walk(inner)
        walk(self.functions)
        walk(self.main)
        return found


class Scope:
    def __init__(self, parent=None):
        self.parent, self.vars = parent, {}

    def all(self):
        names = dict(self.parent.all()) if self.parent else {}
        names.update(self.vars)
        return names


class Generator:
    """Typed i32/bool programs that every backend should accept."""

    effects = True  # try/throw, defer and whole-array print, which bring in strings

    def __init__(self, seed, budget=24):
        self.rng = random.Random(seed)
        self.budget = budget
        self.count = 0
        self.functions = []  # (name, arity)

    def name(self, prefix):
        self.count += 1
        return f"{prefix}{self.count}"

    def pick(self, scope, kind, writable=False):
        names = [n for n, (k, w) in scope.all().items() if k == kind and (w or not writable)]
        return self.rng.choice(names) if names else None

    def literal(self):
        n = self.rng.choice(EDGES) if self.rng.random() < 0.3 else self.rng.randint(-9, 9)
        return f"({n})" if n < 0 else str(n)

    def int_expr(self, scope, depth=2):
        r = self.rng.random()
        if depth <= 0 or r < 0.25:
            var = self.pick(scope, "i32")
            return var if var and self.rng.random() < 0.6 else self.literal()
        if r < 0.55:
            op = self.rng.choice(["+", "-", "*", "%", "&", "|", "^", "<<", ">>", ">>>", "+", "-", "*"])
            right = self.int_expr(scope, depth - 1)
            if op in ("<<", ">>", ">>>") and self.rng.random() < 0.9:
                right = str(self.rng.randint(0, 31))
            return f"({self.int_expr(scope, depth - 1)} {op} {right})"
        if r < 0.62:
            return f"(-{self.int_expr(scope, depth - 1)})"
        if r < 0.72:
            return f"({self.bool_expr(scope, depth - 1)} ? {self.int_expr(scope, depth - 1)} : {self.int_expr(scope, depth - 1)})"
        if r < 0.84 and self.functions:
            fn, arity = self.rng.choice(self.functions)
            return f"{fn}({', '.join(self.int_expr(scope, depth - 1) for _ in range(arity))})"
        arr = self.pick(scope, "arr")
        if arr:
            if self.rng.random() < 0.3:
                return f"{arr}.length"
            index = str(self.rng.randint(0, 3)) if self.rng.random() < 0.7 else self.int_expr(scope, depth - 1)
            return f"{arr}[{index}]"
        return self.literal()

    def bool_expr(self, scope, depth=2):
        r = self.rng.random()
        if depth <= 0 or r < 0.2:
            var = self.pick(scope, "bool")
            return var if var and self.rng.random() < 0.6 else self.rng.choice(["true", "false"])
        if r < 0.65:
            op = self.rng.choice(["<", "<=", ">", ">=", "==", "!="])
            return f"({self.int_expr(scope, depth - 1)} {op} {self.int_expr(scope, depth - 1)})"
        if r < 0.85:
            op = self.rng.choice(["&&", "||"])
            return f"({self.bool_expr(scope, depth - 1)} {op} {self.bool_expr(scope, depth - 1)})"
        return f"(!{self.bool_expr(scope, depth - 1)})"

    def block(self, scope, depth, size, in_function=False):
        out = []
        for _ in range(size):
            if self.budget <= 0:
                break
            self.budget -= 1
            out.extend(self.statement(scope, depth, in_function))
        return out

    def statement(self, scope, depth, in_function):
        r = self.rng.random()
        nested = depth < 3
        if r < 0.18:
            name = self.name("v")
            mutable = self.rng.random() < 0.7
            stmt = Node(f"{'let' if mutable else 'const'} {name}:i32 = {self.int_expr(scope)}")
            scope.vars[name] = ("i32", mutable)
            return [stmt]
        if r < 0.24:
            name = self.name("b")
            stmt = Node(f"let {name}:bool = {self.bool_expr(scope)}")
            scope.vars[name] = ("bool", True)
            return [stmt]
        if r < 0.34:
            var = self.pick(scope, "i32", writable=True)
            if var:
                op = self.rng.choice(["=", "+=", "-=", "*="])
                return [Node(f"{var} {op} {self.int_expr(scope)}")]
        if r < 0.46:
            args = [self.int_expr(scope) if self.rng.random() < 0.75 else self.bool_expr(scope)
                    for _ in range(self.rng.randint(1, 3))]
            return [Node(f"print({', '.join(args)})")]
        if r < 0.56 and nested:
            body = self.block(Scope(scope), depth + 1, self.rng.randint(1, 3), in_function)
            node = Node(f"if {self.bool_expr(scope)} {{", body)
            if self.rng.random() < 0.5:
                node.alt = self.block(Scope(scope), depth + 1, self.rng.randint(1, 2), in_function)
            return [node]
        if r < 0.63 and nested:
            loop = self.name("i")
            inner = Scope(scope)
            inner.vars[loop] = ("i32", False)
            lo, hi = self.rng.randint(-1, 2), self.rng.randint(0, 4)
            return [Node(f"for {loop} in {lo}..{hi} {{", self.block(inner, depth + 1, self.rng.randint(1, 3), in_function))]
        if r < 0.68 and nested:
            counter = self.name("w")
            inner = Scope(scope)
            inner.vars[counter] = ("i32", False)  # the body never writes the counter
            body = [Node(f"{counter} += 1")] + self.block(inner, depth + 1, self.rng.randint(1, 2), in_function)
            return [Node(f"let {counter}:i32 = 0"),
                    Node(f"while {counter} < {self.rng.randint(0, 4)} {{", body)]
        if r < 0.75:
            name = self.name("a")
            items = ", ".join(self.int_expr(scope, 1) for _ in range(self.rng.randint(0, 4)))
            scope.vars[name] = ("arr", False)  # after the items, which cannot name it
            return [Node(f"const {name}:i32[] = [{items}]")]
        if r < 0.82:
            arr = self.pick(scope, "arr")
            if arr:
                choice = self.rng.random()
                if choice < 0.4:
                    return [Node(f"{arr}.push({self.int_expr(scope)})")]
                if choice < 0.7:
                    return [Node(f"{arr}[{self.rng.randint(0, 3)}] = {self.int_expr(scope)}")]
                return [Node(f"print({arr})" if self.effects else f"print({arr}.length)")]
        if r < 0.9 and nested and self.effects:
            body = self.block(Scope(scope), depth + 1, self.rng.randint(1, 3), in_function)
            if self.rng.random() < 0.3:
                body.append(Node(f'throw "t{self.count}"'))
            return [Node("try {", body, [Node('print("caught", e)')], "} catch(e) {")]
        if r < 0.94 and in_function and self.effects:
            return [Node(f"defer print(\"d{self.count}\", {self.int_expr(scope, 1)})")]
        return [Node(f"print({self.int_expr(scope)})")]

    def function(self):
        name = self.name("f")
        arity = self.rng.randint(0, 3)
        params = [f"p{i}" for i in range(arity)]
        scope = Scope()
        for p in params:
            scope.vars[p] = ("i32", False)
        saved = self.budget
        self.budget = self.rng.randint(1, 5)
        body = self.block(scope, 1, self.rng.randint(1, 4), in_function=True)
        self.budget = saved
        body.append(Node(f"return {self.int_expr(scope)}"))
        node = Node(f"fn {name}({', '.join(p + ':i32' for p in params)}):i32 {{", body)
        self.functions.append((name, arity))
        return node

    def program(self):
        functions = [self.function() for _ in range(self.rng.randint(0, 3))]
        main = self.block(Scope(), 0, 32)
        return Program(functions, main)


LEASE_PRELUDE = """import {buffer,borrowRead,read,tryClose} from "std.resource"
fn make(b,d){
    const r=borrowRead(b);const s=borrowRead(d)
    const a=x=>read(r,0)+x
    const c=y=>read(s,0)+y*2
    return [a,c]
}
fn use(f){return f.call(1)}
fn sum(xs){let t=0;for f in xs {t+=f.call(1)};return t}
fn pick(xs,i){return xs[i].call(2)}
fn swap(xs){xs[0]=xs[1]}
fn walk(xs,n){if n==0 {return xs[0].call(3)} return walk(xs,n-1)}
fn all(...gs){return gs.length}
class Runner(n:i32) {run(f)=>f.call(n)}
"""


class LeaseGenerator:
    """Callback-array programs built only from patterns the self-hosted cleanup supports.

    Each group owns two fresh buffers. tryClose reports whether every lease on a
    buffer is gone, so any early release or supported-pattern leak shows up as
    a different true/false or as a released-lease error.
    """

    def __init__(self, seed, budget=14):
        self.rng = random.Random(seed)
        self.budget = budget
        self.count = 0

    def probe(self, groups):
        if not groups:
            return Node('print("none")')
        g = self.rng.choice(groups)
        return Node(f"print(tryClose(b{g}),tryClose(d{g}))")

    def use(self, scope):
        """A reading use of a live array or saved callback."""
        fs, saved = scope["arrays"], scope["saved"]
        r = self.rng.random()
        if saved and r < 0.2:
            g = self.rng.choice(saved)
            return Node(self.rng.choice([f"print({g}.call(1))", f"print(use({g}))", f"print(Runner(2).run({g}))"]))
        if not fs:
            return None
        a = self.rng.choice(fs)
        i = self.rng.randint(0, 1)
        return Node(self.rng.choice([
            f"print({a}[{i}].call({self.rng.randint(0, 5)}))", f"print(use({a}[{i}]))", f"print(sum({a}))",
            f"print(pick({a},{i}))", f"print(walk({a},{self.rng.randint(0, 3)}))", f"print(all(...{a}))",
            f"print(all({a}[0],{a}[1]))", f"print(Runner(3).run({a}[{i}]))", f"print({a}.length)",
            f"for f in {a} {{print(f.call({i}))}}"]))

    def block(self, scope, depth, size):
        out = []
        local = {"arrays": list(scope["arrays"]), "saved": list(scope["saved"]), "groups": scope["groups"]}
        for _ in range(size):
            if self.budget <= 0:
                break
            self.budget -= 1
            r = self.rng.random()
            if r < 0.22:
                self.count += 1
                g = self.count
                scope["groups"].append(g)
                out.append(Node(f"const fs{g}=make(b{g},d{g})"))
                local["arrays"].append(f"fs{g}")
            elif r < 0.32 and local["arrays"]:
                self.count += 1
                name = f"g{self.count}"
                out.append(Node(f"const {name}={self.rng.choice(local['arrays'])}[{self.rng.randint(0, 1)}]"))
                local["saved"].append(name)
            elif r < 0.38 and local["arrays"]:
                a = self.rng.choice(local["arrays"])
                out.append(Node(self.rng.choice([f"{a}[0]={a}[1]", f"swap({a})"])))
            elif r < 0.46 and local["arrays"] and depth < 3:
                self.count += 1
                a = self.rng.choice(local["arrays"])
                out.append(Node(f"const h{self.count}=(k:i32)=>{a}[0].call(k)+{a}.length"))
                out.append(Node(f"print(h{self.count}({self.rng.randint(0, 4)}))"))
            elif r < 0.58 and depth < 3:
                out.append(Node("{", self.block(local, depth + 1, self.rng.randint(1, 3))))
                out.append(self.probe(scope["groups"]))
            elif r < 0.64 and depth < 3:
                body = self.block(local, depth + 1, self.rng.randint(1, 2))
                if self.rng.random() < 0.5 and local["arrays"]:
                    body.append(Node(f"print({self.rng.choice(local['arrays'])}[{self.rng.choice([2, 5])}].call(1))"))
                out.append(Node("try {", body, [Node("print(\"caught\", e)"), self.probe(scope["groups"])],
                                "} catch(e) {"))
            elif r < 0.74:
                out.append(self.probe(scope["groups"]))
            else:
                node = self.use(local)
                if node:
                    out.append(node)
        return out

    def program(self):
        scope = {"arrays": [], "saved": [], "groups": []}
        main = [Node("{", self.block(scope, 1, 12))]
        # Buffers outlive every block so the final probes can name them.
        main[:0] = [Node(f"const b{g}=buffer(1);const d{g}=buffer(1)") for g in scope["groups"]]
        for g in scope["groups"]:
            main.append(Node(f"print(tryClose(b{g}),tryClose(d{g}))"))
        return Program([Node(LEASE_PRELUDE.rstrip("\n"))], main)


EFFECT_PRELUDE = """fn note(n:i32):i32 { print("note", n); return n }
fn boom(n:i32, t:i32):i32 { if n > t { throw "boom" + String(n) } return n }
"""


class EffectGenerator:
    """Default parameters, named arguments and cleanup that prints, throws or overflows."""

    def __init__(self, seed, budget=16):
        self.rng = random.Random(seed)
        self.budget = budget
        self.functions = []  # (name, params, required)

    def small(self, names):
        r = self.rng.random()
        if names and r < 0.45:
            name = self.rng.choice(names)
            return self.rng.choice([name, f"({name} + {self.rng.randint(-2, 3)})", f"({name} * {self.rng.choice([2, 3, 46341])})"])
        if r < 0.6:
            return str(self.rng.choice([2147483647, -2147483647, 65535]))
        return str(self.rng.randint(-3, 5))

    def effect(self, names):
        r = self.rng.random()
        if r < 0.35:
            return f"note({self.small(names)})"
        if r < 0.6:
            return f"boom({self.small(names)}, {self.rng.randint(0, 4)})"
        return self.small(names)

    def function(self, index):
        name = f"f{index}"
        params, required, body = [], 0, []
        for i in range(self.rng.randint(1, 4)):
            p = f"p{i}"
            if params and self.rng.random() < 0.6 or (i > 0 and len(params) > required):
                params.append((p, self.effect([q for q, _ in params])))
            else:
                params.append((p, None))
                required += 1
        names = [p for p, _ in params]
        for _ in range(self.rng.randint(1, 4)):
            r = self.rng.random()
            if r < 0.25:
                body.append(Node(f'defer print("d{index}", {self.small(names)})'))
            elif r < 0.4:
                # defer takes a direct call; note and boom have observable effects.
                call = self.rng.choice([f"note({self.small(names)})", f"boom({self.small(names)}, {self.rng.randint(0, 4)})"])
                body.append(Node(f"defer {call}"))
            elif r < 0.52:
                body.append(Node(f'errdefer print("e{index}", {self.small(names)})'))
            elif r < 0.64:
                body.append(Node(f'if {self.rng.choice(names)} > {self.rng.randint(0, 4)} {{', [Node(f'throw "t{index}"')]))
            elif r < 0.8 and self.functions:
                body.append(Node(f"print({self.call(names)})"))
            else:
                body.append(Node(f'print("f{index}", {", ".join(self.small(names) for _ in range(2))})'))
        body.append(Node(f"return {self.small(names)} + {self.small(names)}"))
        decl = ", ".join(f"{p}:i32" + (f" = {d}" if d is not None else "") for p, d in params)
        self.functions.append((name, [p for p, _ in params], required))
        return Node(f"fn {name}({decl}):i32 {{", body)

    def call(self, names):
        name, params, required = self.rng.choice(self.functions)
        if self.rng.random() < 0.4:
            chosen = params[:required] + [p for p in params[required:] if self.rng.random() < 0.5]
            self.rng.shuffle(chosen)
            return f"{name}({', '.join(f'{p}: {self.effect(names)}' for p in chosen)})"
        count = self.rng.randint(required, len(params))
        return f"{name}({', '.join(self.effect(names) for _ in range(count))})"

    def program(self):
        functions = [self.function(i) for i in range(1, self.rng.randint(2, 5))]
        main = []
        for _ in range(self.budget):
            if self.rng.random() < 0.5:
                main.append(Node("try {", [Node(f"print({self.call([])})")], [Node('print("caught", e)')], "} catch(e) {"))
            else:
                main.append(Node(f"print({self.call([])})"))
        return Program([Node(EFFECT_PRELUDE.rstrip("\n"))] + functions, main)


class ScalarGenerator(Generator):
    """The general profile without strings, exceptions, defer or whole-array print.

    This is the subset the AArch64 Linux target accepts: i32, bool, integer
    arithmetic, control flow, calls and i32 arrays. Checked arithmetic still
    stops the program with a located error.
    """

    effects = False


STRUCT_PRELUDE = """struct Leaf { n: i32, name: string }
struct Tree { id: i32, leaf: Leaf, kids: Tree[], rows: i32[][], size: f64, far: i64, on: bool }
let made = 0
fn leaf(n: i32): Leaf { return Leaf { name: "l" + String(n), n } }
fn tree(id: i32): Tree { made += 1; return Tree { id, leaf: leaf(id), kids: [], rows: [[id]], size: f64(id) / 2.0, far: i64(id) * i64(3000000000), on: id > 2 } }
fn over(t: Tree, id: i32): Tree { const up = tree(id); up.kids.push(t); return up }
fn same(t: Tree, n: i32): Tree { if (n == 0) { return t }; return same(t, n - 1) }
fn count(t: Tree): i32 { let n = 1; for kid in t.kids { n += count(kid) }; return n }
"""


class StructGenerator:
    """Shared, mutable structs. Some writes would make a tree contain itself, which stops the program."""

    prelude = STRUCT_PRELUDE

    def __init__(self, seed, budget=16):
        self.rng = random.Random(seed)
        self.budget = budget
        self.count = 0

    def fresh(self, trees):
        """An expression for a tree, mostly built from existing ones."""
        n, r = self.rng.randint(0, 5), self.rng.random()
        if not trees or r < 0.35:
            return f"tree({n})"
        t = self.rng.choice(trees)
        return self.rng.choice([t, f"over({t}, {n})", f"same({t}, {n * 9})", f"({t}.kids.length > 0 ? {t}.kids[0] : {t})",
                                f"({t}.on ? {t} : tree({n}))"])

    def write(self, trees):
        t, u, n = self.rng.choice(trees), self.rng.choice(trees), self.rng.randint(0, 3)
        safe = [f"{t}.id += {n}", f"{t}.leaf.n -= {n}", f"{t}.leaf = {u}.leaf", f"{t}.leaf = leaf({n})",
                f"{t}.leaf.name = {t}.leaf.name + {u}.leaf.name.slice(0, 1)", f"{t}.size *= 0.5",
                f"{t}.far = {u}.far - i64({n})", f"{t}.on = !{u}.on", f"{t}.rows.push({u}.rows[0])",
                f"{t}.rows[0].push({n})", f"{t}.rows = [[{n}], {u}.rows[0]]", f"{t}.kids = []",
                f"{t}.kids.push(tree({n}))", f"{t}.kids = [tree({n}), tree({n})]",
                f"if ({t}.kids.length > 1) {{ {t}.kids.pop() }}"]
        risky = [f"{t}.kids.push({self.fresh(trees)})", f"{t}.kids[{n}] = {self.fresh(trees)}",
                 f"{t}.kids = {u}.kids", f"{t}.kids = [{self.fresh(trees)}, {u}]"]
        return Node(self.rng.choice(risky if self.rng.random() < 0.12 else safe))

    def show(self, trees):
        t, u = self.rng.choice(trees), self.rng.choice(trees)
        return Node(self.rng.choice([
            f"print({t})", f"print({t}.kids, {t}.leaf)", f"print({t} == {u}, {t}.leaf == {u}.leaf)",
            f"print(count({t}), {t}.far, {t}.size, {t}.on)", f"print(`${{{t}.leaf}}`, {t}.kids.length)",
            f"for kid in {t}.kids {{ print(kid.id, kid == {u}) }}", f"print([{t}.leaf, {u}.leaf])"]))

    def block(self, trees, depth, size):
        out, local = [], list(trees)
        for _ in range(size):
            if self.budget <= 0:
                break
            self.budget -= 1
            r = self.rng.random()
            if r < 0.25 or not local:
                self.count += 1
                word = self.rng.choice(["const", "let"])
                out.append(Node(f"{word} t{self.count} = {self.fresh(local)}"))
                local.append(f"t{self.count}")
            elif r < 0.65:
                out.append(self.write(local))
            elif r < 0.75 and depth < 3:
                body = self.block(local, depth + 1, self.rng.randint(1, 3))
                head = self.rng.choice([f"for i in 0..{self.rng.randint(1, 3)} {{",
                                        f"if ({self.rng.choice(local)}.on) {{"])
                out.append(Node(head, body))
            else:
                out.append(self.show(local))
        return out

    def program(self):
        body = self.block([], 2, 12)
        functions = [Node(self.prelude.rstrip("\n")), Node("fn run(): i32 {", body + [Node("return made")])]
        return Program(functions, self.block([], 1, 8) + [Node("print(run())"), Node("print(made)")])


CLASS_PRELUDE = """interface Sized { size(): i32 }
interface Fold { call(by: i32): i32 }
interface Walk { walk(n: i32): Walk }
let made = 0
class Wide(far: i64, half: f64, id: i32, up: Sized[]) : Tree(id, []) {
  override name(sep: string = "-"): string => super.name(sep) + sep + String(far)
  override size(): i32 { let n = super.size(); for s in up { n += s.size() }; return n }
}
class Tree(id: i32, kids: Tree[], on: bool = id > 3) : Sized, Walk {
  size(): i32 { let n = 1; for kid in kids { n += kid.size() }; return n }
  name(sep: string = "-"): string => "t" + sep + String(id)
  walk(n: i32): Walk { if (n == 0) { return this }; return next(n) }
  next(n: i32): Walk => walk(n - 1)
  add(t: Tree): i32 { kids.push(t); return kids.length }
}
class Turn(id: i32, other: Tree) : Tree(id, [other]) {
  override next(n: i32): Walk { id += 1; if (n % 3 == 0) { return other.walk(n - 1) }; return walk(n - 1) }
}
class Gear(teeth: i32) { spin(): i32 { teeth += 1; return teeth } }
class Hook(fold: Fold, id: i32, ...Gear(id) as gear) : Tree(id, []) {
  override size(): i32 => fold.call(1) + gear.spin()
  override name(sep: string = "+"): string => "h" + sep + String(gear.spin())
}
fn counter(start: i32): Fold { let n = start; return fn Fold(by) { n += by; return n } }
fn sized(all: Sized[]): Sized[] => all
fn sizes(t: Tree): Fold => fn Fold(by) => t.id + by
fn tree(n: i32): Tree {
  made += 1
  if (n % 5 == 0) { return Tree(n, []) }
  if (n % 5 == 1) { return Wide(i64(n) * i64(3000000000), f64(n) / 4.0, n, []) }
  if (n % 5 == 2) { return Hook(counter(n), n) }
  return Turn(n, Tree(n + 1, []))
}
fn over(t: Tree, n: i32): Tree { if (n % 2 == 0) { return Turn(n, t) }; if (n % 3 == 0) { return Hook(sizes(t), n) }; return Wide(i64(n), 0.5, n, [t]) }
"""


class ClassGenerator(StructGenerator):
    """Shared instances of several classes behind one parent type, with methods chosen at run time."""

    prelude = CLASS_PRELUDE

    def fresh(self, trees):
        n, r = self.rng.randint(0, 9), self.rng.random()
        if not trees or r < 0.4:
            return f"tree({n})"
        t = self.rng.choice(trees)
        return self.rng.choice([t, f"over({t}, {n})", f"over({t}, {n * 3})",
                                f"({t}.id > 2 ? {t} : tree({n}))"])

    def write(self, trees):
        t, u, n = self.rng.choice(trees), self.rng.choice(trees), self.rng.randint(0, 9)
        safe = [f"{t}.id += {n}", f"{t}.kids.push(tree({n}))", f"{t}.kids = [tree({n}), tree({n + 1})]", f"{t}.kids = []",
                f"if ({t}.kids.length > 1) {{ {t}.kids.pop() }}", f"{t}.id = {u}.add(tree({n}))"]
        risky = [f"{t}.add({self.fresh(trees)})", f"{t}.kids = [{self.fresh(trees)}, {u}]", f"{t}.kids = {u}.kids",
                 f"if ({t}.kids.length > 0) {{ {t}.kids[0] = {self.fresh(trees)} }}"]
        return Node(self.rng.choice(risky if self.rng.random() < 0.12 else safe))

    def show(self, trees):
        t, u, n = self.rng.choice(trees), self.rng.choice(trees), self.rng.randint(0, 40)
        return Node(self.rng.choice([
            f"print({t})", f"print({t}.name(), {t}.name(\"/\"), {t}.size())", f"print({t} == {u}, {t}.kids)",
            f"print({t}.walk({n}), {t}.id)", f"print({t}.walk({n * 300}) == {t})", f"for kid in {t}.kids {{ print(kid.name(), kid == {u}) }}",
            f"for s in sized([{t}, {u}]) {{ print(s.size()) }}", f"print(`${{{t}}}`, made)"]))


PROFILES = {"general": Generator, "leases": LeaseGenerator, "effects": EffectGenerator,
            "scalar": ScalarGenerator, "structs": StructGenerator, "classes": ClassGenerator}


def generate(seed, budget=24, profile="general"):
    return PROFILES[profile](seed, budget).program()


# ---------------------------------------------------------------- backends

@dataclass
class Outcome:
    kind: str  # ok, rejected, build-error, timeout, signal, resource, invalid
    status: int = 0
    stdout: bytes = b""
    error: tuple = ()  # normalized error
    detail: str = ""


LOCATED = re.compile(r"^(?:.*?):(\d+):(\d+): (.*)$")
SELFHOST = re.compile(r"^jxb: [^:]*:\d+: (.*)$")


def normalize(stderr, level="full"):
    """Last stderr line as (line, column, message), or (message,) for the self-hosted runtime."""
    text = stderr.decode(errors="replace").strip()
    if not text:
        return ()
    last = text.splitlines()[-1]
    match = LOCATED.match(last)
    if match:
        line, column, message = match.groups()
        return (message,) if level == "message" else (int(line), int(column), message)
    match = SELFHOST.match(last)
    if match:
        return (match.group(1),)
    return (last,)


def execute(command, cwd, env=None, timeout=TIMEOUT):
    try:
        p = subprocess.run(command, cwd=cwd, env={} if env is None else env,
                           stdin=subprocess.DEVNULL, capture_output=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        return None
    return p


def runtime_outcome(p, level):
    if p is None:
        return Outcome("timeout")
    if p.returncode < 0 or p.returncode >= 128:
        return Outcome("signal", p.returncode, p.stdout, detail=f"signal {abs(p.returncode) % 128}")
    text = p.stderr.decode(errors="replace")
    if any(marker in text for marker in RESOURCE):
        return Outcome("resource", p.returncode, p.stdout, detail=text.strip()[-200:])
    return Outcome("ok", p.returncode, p.stdout, normalize(p.stderr, level))


def build_outcome(p):
    """None when the build succeeded, otherwise the classified failure."""
    if p is None:
        return Outcome("timeout", detail="build timed out")
    if p.returncode == 0 and not p.stderr:
        return None
    if p.returncode < 0 or p.returncode >= 128:
        return Outcome("signal", p.returncode, detail="build crashed")
    text = p.stderr.decode(errors="replace").strip()
    kind = "rejected" if any(marker in text for marker in REJECTIONS) else "build-error"
    return Outcome(kind, p.returncode, detail=text.splitlines()[-1][:300] if text else "")


@dataclass
class Backend:
    name: str
    level: str = "full"

    def run(self, source, cwd):
        raise NotImplementedError


class VM(Backend):
    def __init__(self, jx):
        super().__init__("vm")
        self.jx = jx

    def run(self, source, cwd):
        p = execute([self.jx, "--diagnostic=json", "run", source], cwd)
        if p is None:
            return Outcome("timeout")
        if p.returncode < 0 or p.returncode >= 128:
            return Outcome("signal", p.returncode, p.stdout)
        error = ()
        if p.stderr:
            try:
                report = json.loads(p.stderr.decode().strip().splitlines()[-1])
            except (ValueError, IndexError):
                # The program wrote to stderr itself, as a usage message does.
                return Outcome("ok", p.returncode, p.stdout, normalize(p.stderr))
            if not isinstance(report, dict):
                return Outcome("ok", p.returncode, p.stdout, normalize(p.stderr))
            if report.get("phase") in ("compile", "file"):
                return Outcome("invalid", p.returncode, p.stdout, detail=report.get("message", ""))
            error = (report.get("line"), report.get("column"), report.get("message"))
        return Outcome("ok", p.returncode, p.stdout, error)


class Command(Backend):
    """Optional build steps, then one run command.

    {src}, {out} and {dir} are substituted. Build products go to outdir when
    given, so a program that lists its own directory does not see them.
    """

    def __init__(self, name, builds, runner, level="full", build_env=None):
        super().__init__(name, level)
        self.builds, self.runner, self.build_env = builds, runner, build_env

    def run(self, source, cwd, outdir=None):
        prefix = f"{outdir}/" if outdir else "./"

        def fill(step, index):
            return [str(a).format(src=source, out=f"{prefix}{self.name}.{index}", dir=prefix) for a in step]

        for index, step in enumerate(self.builds):
            failure = build_outcome(execute(fill(step, index), cwd, env=self.build_env))
            if failure:
                return failure
        return runtime_outcome(execute(fill(self.runner, len(self.builds) - 1), cwd), self.level)


class Control(Backend):
    """Deliberately wrong: the VM with its last stdout line changed. It must be caught."""

    def __init__(self, vm):
        super().__init__("control")
        self.vm = vm

    def run(self, source, cwd):
        outcome = self.vm.run(source, cwd)
        lines = outcome.stdout.splitlines(keepends=True)
        if outcome.kind == "ok" and lines:
            lines[-1] = b"control " + lines[-1]
            outcome = Outcome("ok", outcome.status, b"".join(lines), outcome.error)
        return outcome


def backends(jx, jxc=None, jxb=None, rust=False, qemu=None, cc=None):
    found = [
        Command("jit", [], [jx, "run", "{src}", "--jit"]),
        Command("jit-hot", [], [jx, "run", "{src}", "--jit-hot=1"]),
        Command("elf", [[jx, "build", "{src}", "-o", "{out}"]], ["{out}"]),
    ]
    if rust:
        found.append(Command("rust", [[jx, "build", "{src}", "-o", "{out}", "--backend=rust"]], ["{out}"],
                             build_env={"PATH": os.environ.get("PATH", "")}))
    if jxc and jxb:
        found.append(Command("jxb", [[jxc, "{src}", "{out}"]], [jxb, "run", "{out}"], level="message"))
        found.append(Command("native", [[jxc, "{src}", "{dir}native.jxe", "--native"], [jxb, "link", "{dir}native.jxe", "{out}"]],
                             ["{out}"], level="message"))
    if cc:
        # Sanitizers turn a memory error or a leak into a different result.
        found.append(Command("c", [[jx, "build", "{src}", "-o", "{dir}export.c", "--backend=c"],
                                   [cc, "-std=c11", "-O1", "-w", "-fsanitize=address,undefined",
                                    "-fno-sanitize-recover=all", "{dir}export.c", "-lm", "-o", "{out}"]],
                             ["{out}"], build_env={"PATH": os.environ.get("PATH", "")}))
    if qemu:
        found.append(Command("aarch64", [[jx, "build", "{src}", "-o", "{out}", "--backend=jx", "--target=aarch64-linux"]],
                             [qemu, "{out}"]))
    return found


# ---------------------------------------------------------------- comparison

SELF_HOSTED = ("jxb", "native")


def expected_for(reference, level):
    if level == "message" and reference.error:
        return (reference.error[-1],)
    return reference.error


def compare(reference, outcomes, levels):
    """Divergences from the VM: {backend: (aspect, detail)}. Rejections are not divergences."""
    found = {}
    production_rejects = outcomes.get("elf") is not None and outcomes["elf"].kind == "rejected"
    for name, outcome in outcomes.items():
        if outcome.kind == "build-error" and name in SELF_HOSTED and production_rejects:
            # The self-hosted compiler only has to build what the production compiler builds.
            outcome.kind = "rejected"
        if outcome.kind == "rejected":
            continue
        if outcome.kind == "build-error" and reference.error and outcome.detail.endswith(": " + str(reference.error[-1])):
            # A static check reported the VM's own runtime error before running.
            outcome.kind = "early-error"
            continue
        if outcome.kind != "ok":
            found[name] = (outcome.kind, outcome.detail)
            continue
        aspects = []
        if outcome.status != reference.status:
            aspects.append("status")
        if outcome.stdout != reference.stdout:
            aspects.append("stdout")
        if outcome.error != expected_for(reference, levels[name]):
            aspects.append("error")
        if aspects:
            found[name] = ("+".join(aspects), "")
    return found


def signature(found):
    return frozenset((name, aspect) for name, (aspect, _) in found.items())


def observe(source_text, vm, chosen, cwd):
    path = Path(cwd) / "case.jx"
    path.write_text(source_text)
    reference = vm.run("case.jx", cwd)
    if reference.kind != "ok":
        return reference, {}
    return reference, {b.name: b.run("case.jx", cwd) for b in chosen}


# ---------------------------------------------------------------- shrinking

def shrink(program, holds, limit=400):
    """Greedily delete statements while holds(text) stays true."""
    attempts = 0
    changed = True
    while changed and attempts < limit:
        changed = False
        for container, index in reversed(program.paths()):
            if index >= len(container) or attempts >= limit:
                continue
            removed = container.pop(index)
            attempts += 1
            if holds(program.render()):
                changed = True
                break
            container.insert(index, removed)
    return program


# ---------------------------------------------------------------- driver

def run_seed(seed, vm, chosen, workdir, out, budget, do_shrink=True, profile="general"):
    program = generate(seed, budget, profile)
    text = program.render()
    with tempfile.TemporaryDirectory(dir=workdir) as cwd:
        reference, outcomes = observe(text, vm, chosen, cwd)
    if reference.kind != "ok":
        return {"seed": seed, "result": "invalid" if reference.kind == "invalid" else f"vm-{reference.kind}",
                "detail": reference.detail}
    levels = {b.name: b.level for b in chosen}
    found = compare(reference, outcomes, levels)
    kinds = {name: o.kind for name, o in outcomes.items()}
    row = {"seed": seed, "result": "match" if not found else "mismatch", "kinds": kinds}
    if not found:
        return row
    row["divergence"] = {name: list(v) for name, v in found.items()}
    wanted = signature(found)
    involved = [b for b in chosen if b.name in found]
    case_dir = out / f"seed-{seed}"
    case_dir.mkdir(parents=True, exist_ok=True)
    (case_dir / "original.jx").write_text(text)
    if do_shrink:
        def holds(candidate):
            with tempfile.TemporaryDirectory(dir=workdir) as cwd:
                ref, outs = observe(candidate, vm, involved, cwd)
            return ref.kind == "ok" and signature(compare(ref, outs, levels)) == wanted
        small = shrink(program, holds).render()
        (case_dir / "shrunk.jx").write_text(small)
        row["shrunk_lines"] = small.count("\n")
    row["original_lines"] = text.count("\n")
    return row


# ---------------------------------------------------------------- corpus

def corpus_files(paths):
    """(root, file) pairs: every *.jx directly inside a directory argument, or a single file."""
    found = []
    for path in paths:
        path = path.resolve()
        if path.is_dir():
            found.extend((path, f) for f in sorted(path.glob("*.jx")))
        else:
            found.append((path.parent, path))
    return found


def run_fresh(backend, root, path, workdir):
    """Run one backend on path inside a fresh copy of root."""
    rel = path.relative_to(root)
    with tempfile.TemporaryDirectory(dir=workdir) as tmp:
        copy, products = Path(tmp) / "w", Path(tmp) / "out"
        shutil.copytree(root, copy, symlinks=True)
        products.mkdir()
        if isinstance(backend, Command):
            return backend.run(rel.name, copy / rel.parent, products)
        return backend.run(rel.name, copy / rel.parent)


def describe(outcome):
    return {"kind": outcome.kind, "status": outcome.status,
            "stdout": outcome.stdout.decode(errors="replace"), "error": list(outcome.error), "detail": outcome.detail}


def run_file(root, path, vm, chosen, workdir, out):
    name = path.name if root == path.parent else str(path.relative_to(root))
    first = run_fresh(vm, root, path, workdir)
    if first.kind != "ok":
        return {"file": name, "result": "vm-rejected" if first.kind == "invalid" else f"vm-{first.kind}",
                "detail": first.detail}
    second = run_fresh(vm, root, path, workdir)
    if (second.kind, second.status, second.stdout, second.error) != (first.kind, first.status, first.stdout, first.error):
        return {"file": name, "result": "unstable"}
    outcomes = {b.name: run_fresh(b, root, path, workdir) for b in chosen}
    found = compare(first, outcomes, {b.name: b.level for b in chosen})
    row = {"file": name, "result": "match" if not found else "mismatch",
           "kinds": {n: o.kind for n, o in outcomes.items()}}
    rejected = {n: o.detail for n, o in outcomes.items() if o.kind in ("rejected", "early-error")}
    if rejected:
        row["rejected"] = rejected
    if found:
        row["divergence"] = {n: list(v) for n, v in found.items()}
        case = out / name.replace("/", "__")
        case.mkdir(parents=True, exist_ok=True)
        (case / "vm.json").write_text(json.dumps(describe(first), indent=1, ensure_ascii=False))
        for n in found:
            (case / f"{n}.json").write_text(json.dumps(describe(outcomes[n]), indent=1, ensure_ascii=False))
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--jx", type=Path, default=JX)
    parser.add_argument("--jxc", type=Path, help="self-hosted compiler")
    parser.add_argument("--jxb", type=Path, help="JXB runtime and native linker")
    parser.add_argument("--rust", action="store_true", help="include the strict Rust AOT (needs rustc)")
    parser.add_argument("--qemu", type=Path, help="qemu-aarch64 for the AArch64 cross target")
    parser.add_argument("--cc", type=Path, help="C compiler for the C11 export, with sanitizers")
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--count", type=int, default=100)
    parser.add_argument("--budget", type=int, default=24, help="statements per program")
    parser.add_argument("--profile", choices=sorted(PROFILES), default="general")
    parser.add_argument("--no-shrink", action="store_true")
    parser.add_argument("--control", action="store_true", help="add a deliberately wrong backend to prove detection")
    parser.add_argument("--out", type=Path, required=True, help="new directory for the report and cases")
    parser.add_argument("--show", type=int, help="print the program for one seed and exit")
    parser.add_argument("--corpus", type=Path, nargs="+", metavar="PATH",
                        help="compare existing programs: each *.jx in a directory, or single files")
    args = parser.parse_args()
    if args.show is not None:
        print(generate(args.show, args.budget, args.profile).render(), end="")
        return
    args.out.mkdir(parents=True)
    vm = VM(args.jx.resolve())
    chosen = backends(args.jx.resolve(), args.jxc and args.jxc.resolve(), args.jxb and args.jxb.resolve(),
                      args.rust, args.qemu and args.qemu.resolve(), args.cc and args.cc.resolve())
    if args.control:
        chosen.append(Control(vm))
    rows = []
    if args.corpus:
        for root, path in corpus_files(args.corpus):
            row = run_file(root, path, vm, chosen, args.out, args.out)
            rows.append(row)
            if row["result"] != "match":
                print(row["file"], row["result"],
                      json.dumps(row.get("divergence", row.get("detail", "")), ensure_ascii=False))
    for seed in range(args.seed, args.seed + args.count) if not args.corpus else ():
        row = run_seed(seed, vm, chosen, args.out, args.out, args.budget, not args.no_shrink, args.profile)
        rows.append(row)
        if row["result"] != "match":
            print(seed, row["result"], json.dumps(row.get("divergence", row.get("detail", "")), ensure_ascii=False))
    totals = {}
    for row in rows:
        totals[row["result"]] = totals.get(row["result"], 0) + 1
    per_backend = {}
    for row in rows:
        for name, kind in row.get("kinds", {}).items():
            per_backend.setdefault(name, {}).setdefault(kind, 0)
            per_backend[name][kind] += 1
    source = ({"corpus": [str(p) for p in args.corpus]} if args.corpus else
              {"seed": args.seed, "count": args.count, "budget": args.budget, "profile": args.profile})
    report = {**source,
              "backends": ["vm"] + [b.name for b in chosen], "unavailable": unavailable(args),
              "totals": totals, "per_backend": per_backend, "rows": rows}
    (args.out / "report.json").write_text(json.dumps(report, indent=1, ensure_ascii=False))
    print(json.dumps({"totals": totals, "per_backend": per_backend, "unavailable": report["unavailable"]},
                     ensure_ascii=False))
    if totals.get("mismatch") or totals.get("invalid"):
        raise SystemExit(1)


def unavailable(args):
    missing = []
    if not (args.jxc and args.jxb):
        missing.append("jxb/native (pass --jxc and --jxb)")
    if not args.rust:
        missing.append("rust (pass --rust)")
    if not args.qemu:
        missing.append("aarch64 (pass --qemu)")
    if not args.cc:
        missing.append("c (pass --cc)")
    return missing


if __name__ == "__main__":
    main()
