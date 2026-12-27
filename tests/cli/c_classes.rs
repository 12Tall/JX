//! Classes inside a C export: inheritance, methods chosen at run time,
//! interfaces, components and closures.
use super::c_export::{EXPORT, app, cc, host, matches_vm};
use super::{Project, failure, success};
use std::fs;

// A child can come before its parent. Its fields have other sizes, so a wrong
// offset would show.
const VALUES: &str = r#"interface Shape {
    area(): f64
    scale(by: f64): Shape
}
interface Named { label(): string }
interface Step { call(by: i32): i32 }
class Tile(side: f64, n: i64, last: bool = true) : Square(side) {
    override label() => "tile " + super.label()
    override area() => super.area() * f64(n)
}
class Square(side: f64) : Base("square", true), Shape {
    override area() => side * side
    scale(by) { side *= by; return this }
}
class Base(kind: string, on: bool, tags: string[] = []) : Named {
    area(): f64 => 0.0
    label(): string => kind + "/" + String(tags.length)
    describe(sep: string = " ", end: string = sep + "."): string => label() + sep + String(area()) + end
    mark(s: string) { tags.push(s) }
}
class Early(n: i32) : Late(n) {}
class Middle(n: i32) : Late(n) {}
class Final(n: i32) : Late(n) { override get(): i32 => -n }
class Late(n: i32) { get(): i32 => n }
class Unused(x: i32) : Base("unused", false) { override area() => f64(x) }
class Motor(power: i32) { start(): string { power += 1; return "motor " + String(power) } }
class Cart(name: string, box: Base, ...Motor(5) as motor) : Named {
    label() => name + ":" + motor.start()
}
class Box<T>(items: T[]) { last(): T => items[items.length - 1] }
const s = Square(1.5)
const t = Tile(2.0, 3)
let all: Base[] = [s, t, Base("plain", false)]
for b in all {
    print(b, b.describe(), b.describe("-"), b.describe(end: "!"))
    b.mark("x")
    b.on = !b.on
    print(b.tags, b.on, b.kind)
}
let shapes: Shape[] = [s, t]
for x in shapes { print(x.scale(2.0).area(), x == s, x) }
print(all[0] == s, all[1] != t, all, t.side, t.n, t.last)
const c = Cart("cart", t)
print(c, c.label(), c.start(), c.box.describe())
c.box = s
print(c.box == s, c, c.box.area())
let names: Named[] = [c, t, all[2]]
for n in names { print(n.label()) }
names[0] = names[1]
print(names.pop() == all[2], names[0] == t, names)
fn counter(start: i32): Step {
    let n = start
    return fn Step(by) { n += by; return n }
}
fn twice(f: Step, n: i32): i32 => f(n) + f(n)
const up = counter(10)
let steps: Step[] = [up, counter(0), fn Step(by) => by * 2]
print(up(1), up(2), twice(steps[1], 5), up)
for f in steps { print(f.call(3)) }
fn make(side: f64): Square => Square(side)
fn pick(big: bool): Base { if (big) { return Tile(1.0, 9) }; return make(4.0) }
print(pick(true).describe(), pick(false).describe())
const boxes: Box<string> = Box(["a", "b"])
print(boxes.last(), boxes)
let late: Late[] = [Early(1), Middle(2), Final(3), Late(4)]
for l in late { print(l.get(), l) }
let total = 0.0
for i in 0..300 { const b = pick(i % 3 == 0); b.mark(String(i)); total += b.area() }
print(total)
"#;

/// Tail calls that alternate between classes, results and dispatch.
const TAILS: &str = r#"interface Walk { step(n: i32, seen: i32): i32 }
class Left(next: Walk[]) : Walk {
    step(n, seen) { if (n == 0) { return seen }; return next[n % next.length].step(n - 1, seen + 1) }
}
class Right(next: Walk[], hits: i32 = 0) : Walk {
    step(n, seen) { hits += 1; if (n == 0) { return -seen }; return next[0].step(n - 1, seen) }
}
class Stop : Walk { step(n, seen) => n - seen }
class Again(first: Walk) : Walk {
    step(n: i32, seen: i32): i32 {
        if (n == 0) { return first.step(n, seen) }
        const me: Walk = this
        return me.step(n - 1, seen + 1)
    }
}
const stop = Stop()
print(Left([Right([stop]), stop, Left([stop])]).step(7, 0), Right([stop]).step(0, 9))
print(Again(stop).step(100000, 0))
interface Turn { turn(n: i32): Turn }
class Part(value: i32) : Turn {
    turn(n: i32): Turn { if (n == 0) { return this }; return other(n - 1) }
    other(n: i32): Turn { if (n == 0) { return Whole(value) }; return turn(n - 1) }
}
class Whole(value: i32) : Part(value) {
    override other(n: i32): Turn { value += 1; return turn(n) }
}
let p: Part = Whole(3)
print(p.turn(100000), Part(4).turn(100001))
"#;

#[test]
fn classes_match_the_vm() {
    success(matches_vm("c-classes", VALUES));
    success(matches_vm("c-class-tails", TAILS));
}

#[test]
fn class_writes_that_would_make_a_cycle_fail_like_the_vm() {
    // Only a subclass or a closure can lead back, so the declared type of the
    // stored value does not show the cycle.
    const TREE: &str = "class Node(value: i32) { sum(): i32 => value }\n\
        class Group(kids: Node[], first: Node) : Node(0) {}\n\
        interface Get { call(): i32 }\n\
        class Held(get: Get, all: Get[]) { size(): i32 => all.length }\n\
        fn run(get: Get): i32 => get()\n\
        const a = Group([], Node(1))\n\
        const b: Node = Group([a], a)\n\
        const zero = fn Get() => 0\n\
        const h = Held(zero, [])\n\
        fn hold(h: Held): Get => fn Get() => h.size()\n\
        const own = hold(h)\n\
        a.kids.push(Node(2))\n\
        print(b, run(h.get))\n";
    for (i, (write, expected)) in [
        ("a.kids.push(b)", "14:8: array push would create a cycle"),
        (
            "a.kids[0] = b",
            "14:1: array assignment would create a cycle",
        ),
        ("a.first = b", "property assignment would create a cycle"),
        ("h.get = own", "property assignment would create a cycle"),
        ("h.all.push(own)", "array push would create a cycle"),
    ]
    .into_iter()
    .enumerate()
    {
        let output = matches_vm(&format!("c-class-cycle-{i}"), &format!("{TREE}{write}\n"));
        assert!(!output.stdout.is_empty());
        failure(output, expected);
    }
}

#[test]
fn class_checks_depend_on_the_classes_a_program_creates() {
    let p = Project::new("c-class-graph");
    // Nothing creates Group, so no Node can lead back to a list of nodes, and
    // no List to itself.
    p.write(
        "main.jx",
        "class Node(value: i32) { sum(): i32 => value }\n\
         class Leaf(name: string) : Node(1) { override sum(): i32 => 5 }\n\
         class Group(kids: Node[], list: List) : Node(0) { override sum(): i32 => kids.length }\n\
         class List(all: Node[]) { size(): i32 => all.length }\n\
         let all: Node[] = [Node(1)]\nall.push(Leaf(\"x\"))\n\
         let lists: List[] = []\nlists.push(List(all))\n\
         for n in all { print(n.sum(), n) }\n",
    );
    success(p.jx(&EXPORT));
    let source = fs::read_to_string(p.0.join("out.c")).unwrap();
    assert!(!source.contains("would create a cycle"));
    cc(&p, &["out.c", "-o", "app"]);
    assert_eq!(
        success(app(&p)),
        "1 Node {value: 1}\n5 Leaf {value: 1, name: x}\n"
    );
}

const LIBRARY: &str = r#"interface Item { size(): i32 }
class Leaf(name: string) : Item { size() => 1 }
class Pack(items: Item[], name: string = "pack") : Item {
    size(): i32 { let n = 0; for item in items { n += item.size() }; return n }
}
class Tall(below: Item, name: string) : Pack([below], name: name) { override size(): i32 => 1000 }
interface Next { call(): i32 }
let root = Pack([])
let calls = 0
const next = fn Next() { calls += 1; return calls }
export fn add(name: string): i32 { root.items.push(Leaf(name)); return root.size() }
export fn tower(n: i32) {
  let top: Item = Leaf("end")
  for i in 0..n { top = Tall(top, String(i)) }
  root.items = [top, root.items[root.items.length - 1]]
}
export fn loop(): i32 { root.items.push(Tall(root, "loop")); return 1 }
export fn fail(i: i32): i32 { const all: Item[] = [root, Leaf("x"), Tall(root, "y")]; return all[i].size() + next() }
export fn deep(n: i32): i32 { let top: Item = root; for i in 0..n { top = Pack([top]) }; return top.size() }
export fn show(): string => String(root)
export fn item(): Item => root
"#;

#[test]
fn libraries_keep_and_recover_classes_between_calls() {
    let p = Project::new("c-class-library");
    p.write("main.jx", LIBRARY);
    let mut args = EXPORT.to_vec();
    args.push("--header=out.h");
    success(p.jx(&args));
    let header = fs::read_to_string(p.0.join("out.h")).unwrap();
    assert!(!header.contains("jx_item("), "{header}");
    assert!(header.contains("item: only numbers"), "{header}");
    let output = host(
        &p,
        r#"#include "out.c"
#include "out.h"
#define CHECK(ok) do { if (!(ok)) { const char *e = jxrt_error(); printf("line %d: %s\n", __LINE__, e ? e : "-"); return 1; } } while (0)
#define FAILS(call, message) do { (void)(call); \
    const char *e = jxrt_error(); \
    if (!e || !strstr(e, message)) { printf("line %d: %s\n", __LINE__, e ? e : "no error"); return 1; } } while (0)
static int live(void) {
    int n = 0;
    for (jxrt_link *l = jxrt_links; l; l = l->next) {
        if (l->next && l->next->prev != l) return -1;
        if (l->kind == JXRT_ARRAY && ((jxrt_array *)(void *)(l + 1))->link) return -2;
        if (l->kind == JXRT_RECORD && ((jxrt_record *)(void *)(l + 1))->link) return -3;
        n++;
    }
    return n;
}
int main(void) {
    size_t n;
    jxrt_return_errors();
    CHECK(jx_add("a", 1) == 1 && jx_add("b", 1) == 2 && !jxrt_error());
    CHECK(jx_fail(0) == 3 && jx_fail(1) == 3 && jx_fail(2) == 1003 && !jxrt_error());
    int before = live();
    for (int i = 0; i < 50; i++) {
        FAILS(jx_fail(3), ": index out of bounds");
        FAILS(jx_loop(), ": array push would create a cycle");
        /* The calls stop inside a method that dispatch selected. */
        FAILS(jx_deep(2000), ": call depth exceeded");
        CHECK(live() == before);
    }
    CHECK(jx_deep(100) == 2 && !jxrt_error() && live() == before);
    jx_tower(3);
    CHECK(!jxrt_error() && jx_add("c", 1) == 1002);
    char *s = jx_show(&n);
    CHECK(s && !strcmp(s, "Pack {items: [Tall {items: [Tall {items: [Tall {items: [Leaf {name: end}], name: 0, "
        "below: Leaf {name: end}}], name: 1, below: Tall {items: [Leaf {name: end}], name: 0, below: Leaf {name: end}}}], "
        "name: 2, below: Tall {items: [Tall {items: [Leaf {name: end}], name: 0, below: Leaf {name: end}}], name: 1, "
        "below: Tall {items: [Leaf {name: end}], name: 0, below: Leaf {name: end}}}}, Leaf {name: b}, Leaf {name: c}], name: pack}"));
    jxrt_free(s);
    /* Printing would follow 2^100000 paths. A cycle check visits each value once. */
    jx_tower(100000);
    CHECK(!jxrt_error());
    before = live();
    FAILS(jx_loop(), ": array push would create a cycle");
    CHECK(live() == before);
    jx_tower(1);
    CHECK(!jxrt_error() && live() < 100);
    return 0;
}
"#,
    );
    assert!(output.is_empty(), "{output}");
}
