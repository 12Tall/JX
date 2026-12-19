//! Public contracts for the embedded std.collections classes.
use super::*;

#[test]
fn example_counts_in_arrival_order_and_reverses_history() {
    let p = Project::new("collections-example");
    p.write("main.jx", include_str!("../../examples/collections.jx"));
    success(p.jx(&["check", "main.jx"]));
    assert_eq!(success(p.backends()), "梨 2\n桃 1\n[桃, 梨]\n");
}

#[test]
fn updates_deletions_and_snapshots_preserve_insertion_order() {
    let p = Project::new("collections-order");
    p.write(
        "main.jx",
        r#"
import { Map, Set } from "std.collections"
const m = Map<i64, string>()
const s = Set<i64>()
for key in [i64(1), 4294967297, i64(3)] {
    print(m.set(key, "old"), s.add(key))
}
print(m.set(4294967297, "new"), s.add(4294967297), m.get(1))
const keys = m.keys()
const values = m.values()
const members = s.values()
print(m.has(4294967297), s.has(4294967297), m.delete(4294967297), s.delete(4294967297))
print(m.delete(4294967297), s.delete(4294967297), m.getOr(4294967297, "none"))
m.set(4294967297, "last")
s.add(4294967297)
print(keys, values, members)
print(m.keys(), m.values(), s.values())
for key in m.keys() { m.delete(key) }
print(m.isEmpty(), s.clear(), s.isEmpty())
"#,
    );
    assert_eq!(
        success(p.backends()),
        concat!(
            "true true\ntrue true\ntrue true\nfalse false old\n",
            "true true true true\nfalse false none\n",
            "[1, 4294967297, 3] [old, new, old] [1, 4294967297, 3]\n",
            "[1, 3, 4294967297] [old, old, last] [1, 3, 4294967297]\ntrue 3 true\n",
        )
    );
}

#[test]
fn growth_and_mixed_queue_transfers_keep_every_item() {
    let p = Project::new("collections-growth");
    p.write(
        "main.jx",
        r#"
import { Map, Set, Queue, Stack } from "std.collections"
const m = Map<i32, i32>()
const s = Set<i32>()
const q = Queue<i32>()
const stack = Stack<i32>()
for i in 0..257 {
    m.set(i, i * 2)
    s.add(i)
    q.enqueue(i)
    stack.push(i)
}
print(m.size(), s.size(), q.size(), stack.size(), q.peek(), stack.peek())
for i in 0..128 {
    if q.dequeue() != i { print("wrong front") }
    q.enqueue(i + 257)
}
const fifo = q.values()
const lifo = stack.values()
for i in 0..257 {
    if m.get(i) != i * 2 { print("wrong value") }
    if !s.has(i) { print("lost") }
    if fifo[i] != i + 128 { print("wrong FIFO snapshot") }
    if q.dequeueOr(-1) != fifo[i] { print("wrong queue") }
    if lifo[i] != 256 - i { print("wrong LIFO snapshot") }
    if stack.popOr(-1) != lifo[i] { print("wrong stack") }
}
print(m.clear(), s.clear(), q.isEmpty(), stack.isEmpty())
print(q.peekOr(-1), stack.peekOr(-2), q.dequeueOr(-3), stack.popOr(-4))
print(q.enqueue(1), q.enqueue(2), q.dequeue(), q.enqueue(3), q.peek(), q.clear())
print(stack.push(9), stack.clear(), q.values(), stack.values())
"#,
    );
    assert_eq!(
        success(p.backends()),
        "257 257 257 257 0 256\n257 257 true true\n-1 -2 -3 -4\n1 2 1 2 2 2\n1 1 [] []\n"
    );
}

#[test]
fn aliases_share_specializations_across_modules_and_formatting() {
    let p = Project::new("collections-import");
    p.write(
        "shelf.jx",
        r#"
import {Map as Table} from "std.collections"
export fn make(): Table<string, int32> => Table<string, i32>()
export fn add(m:Table<string,i32>, k:string):i32 {
    m.set(k,m.getOr(k,0)+1)
    return m.get(k)
}
"#,
    );
    p.write(
        "main.jx",
        r#"
import {Map, Map as Counter} from "std.collections"
import {make, add} from "./shelf"
const table: Map<string,i32> = make()
const another: Counter<string,i32> = Map<string,int32>()
print(add(table,"🎯"),add(table,"🎯"),add(another,"🎯"),table.values(),another.values())
"#,
    );
    success(p.jx(&["fmt", "--write", "main.jx"]));
    let formatted = fs::read_to_string(p.0.join("main.jx")).unwrap();
    assert!(formatted.contains("Counter<string, i32>"), "{formatted}");
    success(p.jx(&["check", "main.jx"]));
    assert_eq!(success(p.backends()), "1 2 1 [2] [1]\n");
}

#[test]
fn empty_access_fails_consistently_without_a_fallback() {
    let p = Project::new("collections-empty");
    for (call, reason) in [
        ("Map<bool, i32>().get(false)", "index out of bounds"),
        ("Queue<string>().peek()", "index out of bounds"),
        ("Stack<bool>().peek()", "index out of bounds"),
        ("Queue<i32>().dequeue()", "cannot pop an empty array"),
        ("Stack<i32>().pop()", "cannot pop an empty array"),
    ] {
        p.write(
            "main.jx",
            &format!("import {{Map, Queue, Stack}} from 'std.collections'\nprint({call})"),
        );
        failure(p.backends(), reason);
    }
}

#[test]
fn rejects_bad_arguments_and_incompatible_instances() {
    let p = Project::new("collections-types");
    for (body, error) in [
        ("Map()", "expects two type arguments"),
        ("Map<i32>()", "expects two type arguments"),
        ("Stack<i32,bool>()", "expects one type argument"),
        ("Set<f64>()", "collection keys must be"),
        ("Map<f64,bool>()", "collection keys must be"),
        ("Queue<User>()", "unsupported collection type argument"),
        ("Map<i32,i32>([])", "expects no constructor arguments"),
        (
            "const m: Map<string,i64> = Map<i32,bool>()",
            "expected matching struct type",
        ),
        ("const Stack = 4", "already defined"),
        ("import {Heap} from 'std.collections'", "does not export"),
    ] {
        p.write(
            "main.jx",
            &format!("import {{Map, Set, Queue, Stack}} from 'std.collections'\n{body}"),
        );
        for action in ["check", "run"] {
            failure(p.jx(&[action, "main.jx"]), error);
        }
        p.rejects_build(error);
        failure(p.jx(&["build", "main.jx", "-o", "app"]), error);
        assert!(!p.0.join("app").exists());
    }
    failure(
        p.run("import {Stack} from 'std.collections/Stack<i32>'"),
        "unknown standard module",
    );
}

#[test]
fn method_types_and_private_storage_are_enforced() {
    let p = Project::new("collections-methods");
    for (body, error) in [
        ("Map<string,i32>().set(1,2)", "expected string"),
        (
            "Map<string,i32>().set('a',false)",
            "expected an in-range i32",
        ),
        ("Queue<i32>().enqueue('x')", "expected an in-range i32"),
        ("Stack<i32>()._items", "property '_items' not found"),
        ("Set<bool>()._find(false)", "unknown method '_find'"),
    ] {
        failure(
            p.run(&format!(
                "import {{Map, Set, Queue, Stack}} from 'std.collections'\nprint({body})"
            )),
            error,
        );
        p.rejects_build("");
        failure(p.jx(&["build", "main.jx", "-o", "app"]), "");
        assert!(!p.0.join("app").exists());
    }
}

#[test]
fn displaying_a_collection_keeps_its_storage_private() {
    let p = Project::new("collections-display");
    p.write(
        "main.jx",
        r#"
import { Map, Queue as Q } from "std.collections"
const m = Map<string, bool>()
m.set("private", true)
print(m, Q<string>())
"#,
    );
    assert_eq!(
        success(p.backends()),
        "Map<string,bool> {} Queue<string> {}\n"
    );
}

#[test]
fn floating_values_keep_backend_signature_limits() {
    let p = Project::new("collections-float");
    let source = r#"
import {Map, Stack, Queue} from "std.collections"
const m = Map<string,f64>()
const s = Stack<f64>()
const q = Queue<f64>()
print(m.set("x",1.25),m.get("x"),m.values())
print(s.push(2.25),s.pop())
print(q.enqueue(3.25),q.dequeue())
"#;
    let expected = "true 1.25 [1.25]\n1 2.25\n1 3.25\n";
    assert_eq!(success(p.run(source)), expected);
    p.rejects_build("strict AOT requires");
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    check_float_elf(&p.0, expected);
}

fn repl_session(input: &[u8]) -> Output {
    let mut child = Command::new(JX)
        .arg("repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    out
}

#[test]
fn repl_keeps_successful_imports_and_discards_failed_aliases() {
    let out = repl_session(
        br#"import {Map as Table} from "std.collections"
const t = Table<string,i32>()
t.set("x",3)
import {Set as Saved} from "std.collections"; missing()
const Saved = 4
print(Saved, t.get("x"), Table<string,i32>().isEmpty())
.exit
"#,
    );
    assert_eq!(out.stdout, b"true\n4 3 true\n");
    let errors = String::from_utf8(out.stderr).unwrap();
    assert_eq!(errors.lines().count(), 1, "{errors}");
    assert!(errors.contains("unknown function 'missing'"));
}

#[test]
fn vector_example_edits_a_route_without_altering_the_snapshot() {
    let p = Project::new("vector-example");
    p.write("main.jx", include_str!("../../examples/vector.jx"));
    success(p.jx(&["check", "main.jx"]));
    assert_eq!(
        success(p.backends()),
        "[东京, 京都, 大阪]\n京都 [名古屋, 大阪]\n2 4\n"
    );
}

#[test]
fn vector_grows_reuses_capacity_and_removes_in_both_orders() {
    let p = Project::new("vector-growth");
    p.write(
        "main.jx",
        r#"
import { Vector as Vec } from "std.collections"
const v: Vec<i32> = Vec<int32>()
const alias = v
print(v.reserve(10), v.reserve(2), v.size(), v.isEmpty(), v.popOr(-5))
for i in 0..2049 { v.push(i) }
for i in 0..2049 {
    if alias.get(i) != i { print("wrong item") }
}
print(v.size(), v.capacity() >= v.size(), v.getOr(-1,-2), v.getOr(2049,-3))
print(v.insert(0, -1), v.insert(v.size(), 2049), v.remove(0), v.get(0), v.pop())
print(v.swapRemove(1), v.get(1), v.swapRemove(v.size() - 1), v.size())
const capacity = v.capacity()
print(alias.clear(), v.isEmpty(), v.capacity() == capacity, v.values())
print(v.push(42), v.capacity() == capacity, v.shrinkToFit(), v.capacity(), v.get(0))
print(v.clear(), v.shrinkToFit(), v.capacity())
"#,
    );
    assert_eq!(
        success(p.backends()),
        concat!(
            "10 10 0 true -5\n2049 true -2 -3\n2050 2051 -1 0 2049\n",
            "1 2048 2047 2047\n2047 true true []\n1 true 1 1 42\n1 0 0\n",
        )
    );
}

#[test]
fn vector_respects_scalar_types_and_hides_spare_slots() {
    let p = Project::new("vector-types");
    p.write(
        "main.jx",
        r#"
import { Vector } from "std.collections"
const w = Vector<i64>()
const b = Vector<bool>()
print(w.reserve(2), w.push(4294967297), w.set(0, 2), w.pop(), w.size())
print(b.reserve(2), b.push(true), b.getOr(0, false), b.pop(), b.values())
"#,
    );
    assert_eq!(
        success(p.backends()),
        "2 1 4294967297 2 0\n2 1 true true []\n"
    );
    let float = r#"import {Vector} from 'std.collections'
const v = Vector<f64>()
print(v.reserve(3), v.push(1.25), v.pop(), v.size())"#;
    let expected = "3 1 1.25 0\n";
    assert_eq!(success(p.run(float)), expected);
    p.rejects_build("strict AOT requires");
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    check_float_elf(&p.0, expected);
    failure(
        p.run("import {Vector} from 'std.collections'; Vector<i32>().push(false)"),
        "expected an in-range i32",
    );
    p.rejects_build("expected I32");
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    failure(machine::compile(&p), "expected i32");
}

#[test]
fn vector_invalid_edits_leave_the_live_prefix_untouched() {
    let out = repl_session(
        br#"import {Vector} from "std.collections"
const v = Vector<i32>()
v.reserve(8)
v.pop()
v.push(1)
v.insert(2,3)
v.set(1,4)
v.remove(-1)
v.swapRemove(4)
v.get(1)
print(v.values(), v.size(), v.capacity())
.exit
"#,
    );
    assert_eq!(out.stdout, b"8\n1\n[1] 1 8\n");
    let errors = String::from_utf8(out.stderr).unwrap();
    assert_eq!(errors.lines().count(), 6, "{errors}");
    assert!(
        errors
            .lines()
            .all(|line| line.contains("index out of bounds")),
        "{errors}"
    );
    let p = Project::new("vector-bounds");
    p.write("main.jx", "import {Vector} from 'std.collections'\nconst v = Vector<i32>()\nv.reserve(4)\nv.insert(1, 5)");
    failure(p.backends(), "index out of bounds");
}

#[test]
fn hash_aliases_handle_chain_deletions_and_reinsertions() {
    let p = Project::new("hash-collisions");
    // All five integers have the same low three bits in the initial table.
    p.write(
        "main.jx",
        r#"
import { Map, HashMap, Set, HashSet } from "std.collections"
const m: Map<i32, i32> = HashMap<i32, i32>()
const s: HashSet<i32> = Set<i32>()
for k in [0, 8, 16, 24, 32] {
    m.set(k, k + 1)
    s.add(k)
}
print(m.set(24, 100), s.add(24), m.keys(), m.values())
for k in [16, 32, 0] {
    print(m.delete(k), s.delete(k), m.has(k), s.has(k))
}
print(m.get(8), m.get(24), m.delete(16), s.delete(16))
print(m.set(16, 99), s.add(16), m.keys(), m.values(), s.values())
"#,
    );
    assert_eq!(
        success(p.backends()),
        concat!(
            "false false [0, 8, 16, 24, 32] [1, 9, 17, 100, 33]\n",
            "true true false false\ntrue true false false\ntrue true false false\n",
            "9 100 false false\ntrue true [8, 24, 16] [9, 100, 99] [8, 24, 16]\n",
        )
    );
}

#[test]
fn hash_growth_and_compaction_preserve_every_live_pair() {
    let p = Project::new("hash-rebuild");
    p.write(
        "main.jx",
        r#"
import { HashMap as Table, HashSet } from "std.collections"
const m = Table<i32, i32>()
const s = HashSet<i32>()
for i in 0..1025 {
    m.set(i, -i)
    s.add(i)
}
for i in 0..1000 {
    m.delete(i)
    s.delete(i)
}
for i in 0..128 {
    m.set(i, -i)
    s.add(i)
}
const keys = m.keys()
const members = s.values()
const values = m.values()
for i in 0..153 {
    const k = i < 25 ? 1000 + i : i - 25
    if keys[i] != k { print("wrong key") }
    if values[i] != -k { print("wrong value") }
    if members[i] != k { print("wrong member") }
    if m.get(k) != -k { print("lookup failed") }
    if !s.has(k) { print("missing member") }
}
print(m.size(), s.size(), m.has(999), s.has(999), m.clear(), s.clear())
print(m.set(-2147483648, 7), s.add(-2147483648), m.get(-2147483648))
"#,
    );
    assert_eq!(
        success(p.backends()),
        "153 153 false false 153 153\ntrue true 7\n"
    );
}

#[test]
fn hash_string_keys_compare_dynamic_utf8_including_nuls() {
    let p = Project::new("hash-strings");
    p.write(
        "main.jx",
        r#"
import { HashMap, HashSet } from "std.collections"
import { fromCode } from "std.ascii"
const m = HashMap<string, i32>()
const s = HashSet<string>()
const zero = fromCode(0)
for key, i in ["", "梨", "梨🎯", "梨" + zero, "梨" + zero + "🎯"] {
    m.set(key, i)
    s.add(key)
}
print(m.get(""), m.get("梨"), m.get("梨" + "🎯"), m.get("梨" + zero), m.get("梨" + zero + "🎯"))
print(m.set("梨🎯", 12), m.get("梨" + "🎯"), s.add("梨" + "🎯"), s.size())
print(m.delete("梨" + zero), m.has("梨"), s.delete(""), s.has("梨🎯"))
"#,
    );
    assert_eq!(
        success(p.backends()),
        "0 1 2 3 4\nfalse 12 false 5\ntrue true true true\n"
    );
}
