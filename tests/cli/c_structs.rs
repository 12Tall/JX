//! Structs inside a C export. Values keep the identity, output, errors and
//! positions that they have in the VM.
use super::c_export::{EXPORT, app, cc, host, matches_vm};
use super::{Project, failure, success};
use std::fs;

const VALUES: &str = r#"struct Point { x: i32, y: f64, label: string }
struct Wide { a: bool, b: i64, c: bool, d: u64, e: i32, f: f64 }
struct Shape { at: Point, corners: Point[], rows: i32[][], names: [string; 2] }
struct Empty {}
class Counter(n: i32, step: i32 = 2) {
    next(): i32 { n += step; return n }
}
fn point(x: i32): Point => Point { label: "p" + String(x), y: f64(x) / 2.0, x }
fn move(p: Point, by: i32): Point { p.x += by; p.label = p.label + "!"; return p }
fn last(points: Point[], n: i32): Point { if (n == 0) { return points[points.length - 1] }; return last(points, n - 1) }
let origin = point(0)
const w = Wide { a: true, b: -9223372036854775807, c: false, d: u64(18446744073709551615), e: -1, f: 0.1 }
w.b += 5
w.d -= 1
w.c = !w.c
print(w, w.b, w.d, w.e, w.f, Empty {})
const s = Shape { at: origin, corners: [point(1), origin], rows: [[1], []], names: ["a", "甲\n"] }
move(origin, 7)
s.rows[1].push(s.at.x)
s.names[0] = s.corners[1].label
print(s, `${s.at}`, s.corners)
print(s.at == s.corners[1], s.corners[0] == point(1), s.at != origin)
const popped = s.corners.pop()
popped.y = 2.5
s.corners.push(move(point(3), 1))
s.corners[0] = popped
s.at = point(9)
print(s, origin, popped == origin, last(s.corners, 5000).x)
const { x, label } = s.at
print(x, label)
const c = Counter(1)
c.next()
const d = c
print(c.next(), d, c == d, Counter(1, step: 3).next())
let total = 0
for i in 0..200 { const p = point(i); total += move(p, i).x }
print(total)
"#;

/// Many paths lead to each node, so a walk has to visit each only once.
const GRAPH: &str = r#"struct Node { value: i32, next: Node[], other: Pair[] }
struct Pair { left: Node[], right: Node[] }
fn node(value: i32): Node => Node { value, next: [], other: [] }
let top = node(0)
for i in 1..60 {
    const up = node(i)
    up.next.push(top)
    up.next.push(top)
    up.other.push(Pair { left: [top], right: up.next })
    top = up
}
"#;

#[test]
fn structs_match_the_vm() {
    success(matches_vm("c-structs", VALUES));
}

#[test]
fn struct_writes_that_would_make_a_cycle_fail_like_the_vm() {
    const TREE: &str = "struct Node { value: i32, kids: Node[] }\n\
        const a = Node { value: 1, kids: [] }\n\
        const b = Node { value: 2, kids: [a] }\n\
        const c = Node { value: 3, kids: [b, a] }\n\
        a.kids.push(Node { value: 4, kids: [] })\n\
        c.kids[1] = a\n\
        print(c)\n";
    for (i, (write, expected)) in [
        ("a.kids.push(c)", "8:8: array push would create a cycle"),
        ("a.kids.push(a)", "8:8: array push would create a cycle"),
        (
            "a.kids[0] = b",
            "8:1: array assignment would create a cycle",
        ),
        ("a.kids[1] = b", "8:1: index out of bounds"),
        (
            "a.kids = [Node { value: 5, kids: [c] }]",
            "property assignment would create a cycle",
        ),
        (
            "a.kids = c.kids",
            "property assignment would create a cycle",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let output = matches_vm(&format!("c-struct-cycle-{i}"), &format!("{TREE}{write}\n"));
        assert!(!output.stdout.is_empty());
        failure(output, expected);
    }
}

#[test]
fn c_walks_of_deep_and_shared_structs_finish_without_recursion() {
    let shared = format!(
        "{GRAPH}let low = top\n\
         while (low.value > 0) {{ low = low.next[0] }}\n\
         top.next[0] = node(-1)\nprint(top.next[0], low.value)\nlow.next.push(top)\n"
    );
    failure(
        matches_vm("c-struct-shared", &shared),
        "array push would create a cycle",
    );
    success(matches_vm(
        "c-struct-deep",
        "struct Node { value: i32, kids: Node[] }\n\
         fn chain(n: i32): Node {\n\
         let a = Node { value: 0, kids: [] }\n\
         for i in 1..n { a = Node { value: i, kids: [a] } }\n\
         return a\n}\n\
         let top = chain(100000)\n\
         const root = Node { value: -1, kids: [] }\n\
         root.kids.push(top)\n\
         print(root)\n\
         top = chain(3)\n\
         root.kids.pop()\n\
         print(root, top)\n",
    ));
}

const LIBRARY: &str = r#"struct Node { value: i32, name: string, kids: Node[] }
struct Point { x: i32, y: i32 }
let root = Node { value: 0, name: "root", kids: [] }
let point = Point { x: 1, y: 2 }
fn chain(n: i32): Node {
  let a = Node { value: 0, name: "end", kids: [] }
  for i in 1..n { a = Node { value: i, name: String(i), kids: [a] } }
  return a
}
export fn distance(x: i32, y: i32): i32 { const p = Point { x, y }; return p.x + p.y }
export fn build(n: i32) { root.kids = [chain(n)] }
export fn lose(n: i32): i32 { const a = chain(n); const all = [a, root]; return all[n].value }
export fn loop(): i32 {
  const kid = Node { value: 7, name: "kid", kids: [root] }
  root.name = root.name + "+"
  root.kids.push(kid)
  return 1
}
export fn add(value: i32): i32 {
  root.kids.push(Node { value, name: "new", kids: [] })
  point.x += value
  return root.kids.length
}
export fn share(n: i32): i32 {
  let a = chain(1)
  for i in 1..n { a = Node { value: i, name: "both", kids: [a, a] } }
  const low = chain(1)
  const b = chain(1)
  const c = Node { value: 0, name: "same array", kids: a.kids }
  low.kids.push(a)
  low.kids.push(Node { value: 0, name: "mixed", kids: [a, b, c, a] })
  root.kids = [low, a, low]
  return a.value
}
export fn show(): string => String(root) + String(point)
export fn origin(): Point => point
export fn width(p: Point): i32 => p.x
export fn all(): Point[] => [point]
"#;

#[test]
fn libraries_keep_and_recover_structs_between_calls() {
    let p = Project::new("c-struct-library");
    p.write("main.jx", LIBRARY);
    let mut args = EXPORT.to_vec();
    args.push("--header=out.h");
    success(p.jx(&args));
    let header = fs::read_to_string(p.0.join("out.h")).unwrap();
    assert!(header.contains("int32_t jx_distance(int32_t a0, int32_t a1);"));
    // Structs stay inside the library.
    for name in ["origin", "width", "all"] {
        assert!(!header.contains(&format!("jx_{name}(")), "{header}");
        assert!(
            header.contains(&format!("{name}: only numbers")),
            "{header}"
        );
    }
    let output = host(
        &p,
        r#"#include "out.c"
#include "out.h"
#define CHECK(ok) do { if (!(ok)) { const char *e = jxrt_error(); printf("line %d: %s\n", __LINE__, e ? e : "-"); return 1; } } while (0)
#define FAILS(call, message) do { (void)(call); \
    const char *e = jxrt_error(); \
    if (!e || strcmp(e, message)) { printf("line %d: %s\n", __LINE__, e ? e : "no error"); return 1; } } while (0)
static int live(void) {
    int n = 0;
    for (jxrt_link *l = jxrt_links; l; l = l->next) {
        if (l->next && l->next->prev != l) return -1;
        /* No value is marked between calls. */
        if (l->kind == JXRT_ARRAY && ((jxrt_array *)(void *)(l + 1))->link) return -2;
        if (l->kind == JXRT_RECORD && ((jxrt_record *)(void *)(l + 1))->link) return -3;
        n++;
    }
    return n;
}
int main(void) {
    size_t n;
    jxrt_return_errors();
    CHECK(jx_distance(3, 4) == 7 && !jxrt_error());
    int before = live();
    CHECK(before == 3);
    for (int i = 0; i < 50; i++) {
        FAILS(jx_lose(20), "main.jx:12:86: index out of bounds");
        CHECK(live() == before);
    }
    /* A failed check leaves no marks, and the message has its own position. */
    for (int i = 0; i < 3; i++) FAILS(jx_loop(), "main.jx:16:13: array push would create a cycle");
    CHECK(jx_add(5) == 1 && jx_add(6) == 2 && !jxrt_error());
    char *s = jx_show(&n);
    CHECK(s && !strcmp(s, "Node {value: 0, name: root+++, kids: [Node {value: 5, name: new, kids: []}, "
        "Node {value: 6, name: new, kids: []}]}Point {x: 12, y: 2}"));
    jxrt_free(s);
    /* 2^50 paths, but few values. */
    CHECK(jx_share(51) == 50 && !jxrt_error());
    before = live();
    CHECK(before == 4 + 2 * 51 + 2 + 2 + 1 + 2);
    FAILS(jx_loop(), "main.jx:16:13: array push would create a cycle");
    CHECK(live() == before);
    /* Deep values survive a failure that frees other deep values. */
    jx_build(100000);
    CHECK(!jxrt_error());
    before = live();
    FAILS(jx_lose(100000), "main.jx:12:86: index out of bounds");
    CHECK(live() == before);
    CHECK(jx_add(1) == 2 && live() == before + 2);
    jx_build(1);
    CHECK(!jxrt_error() && live() == 6);
    return 0;
}
"#,
    );
    assert!(output.is_empty(), "{output}");
}

#[test]
fn struct_checks_and_links_exist_only_where_types_can_form_a_cycle() {
    let p = Project::new("c-struct-graph");
    p.write(
        "main.jx",
        "struct P { x: i32 }\nstruct Q { ps: P[] }\nconst q = Q { ps: [] }\n\
         q.ps.push(P { x: 1 })\nq.ps = [P { x: 2 }]\nprint(q)\n",
    );
    success(p.jx(&EXPORT));
    let source = fs::read_to_string(p.0.join("out.c")).unwrap();
    // Debug builds of jx also check the other writes, with another message.
    assert!(!source.contains("would create a cycle"));
    assert_eq!(
        source.starts_with("#define JXRT_GRAPH"),
        cfg!(debug_assertions)
    );
    cc(&p, &["out.c", "-o", "app"]);
    assert_eq!(success(app(&p)), "Q {ps: [P {x: 2}]}\n");
}
