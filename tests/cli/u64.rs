use super::{Project, failure, success};

const RANGE: &str = r#"const top: u64 = 18446744073709551615
const half: u64 = 9223372036854775808
const zero: u64 = 0
print(top, half, zero, half - 1)
print(top == 18446744073709551615, half > 9223372036854775807, zero < 1)
let x = u64(5)
x += 1
print(x * 2, x % 4, x << 61, top >> 63, top >>> 1, top & 255, x | 8, ~zero)
print(u64(2.0), u64(i64(7)), i64(half - 1), f64(top), String(top), `${half}`)
print(JSON.stringify([top, half]))
switch (x) { case 6: print("six"); break; default: print("other") }
"#;

// The boundaries 0, 2^63 - 1, 2^63 and 2^64 - 1 keep all 64 bits through
// arithmetic, comparisons, shifts, conversions and every decimal output.
#[test]
fn u64_keeps_the_full_range_through_operations_and_output() {
    let p = Project::new("u64-range");
    let out = success(p.run(RANGE));
    assert_eq!(
        out,
        "18446744073709551615 9223372036854775808 0 9223372036854775807\n\
         true true true\n\
         12 2 13835058055282163712 1 9223372036854775807 255 14 18446744073709551615\n\
         2 7 9223372036854775807 18446744073709552000 18446744073709551615 9223372036854775808\n\
         [18446744073709551615,9223372036854775808]\n\
         six\n"
    );
    success(p.jx(&["check", "main.jx"]));
}

const SHAPES: &str = r#"struct Pair { lo: u64, hi: u64 }
class Counter(total: u64 = 18446744073709551615) {
    add(n: u64): u64 { this.total = this.total - n; return this.total }
}
fn biggest(): u64 { return 18446744073709551615 }
fn scale(v: u64, by: u64 = 2): u64 => v * by
const fixed: [u64; 2] = [0, 9223372036854775808]
const grow: u64[] = []
grow.push(biggest())
grow.push(fixed[1] - 1)
const p = Pair { lo: 1, hi: biggest() }
const c = Counter()
print(fixed, grow, p.hi - p.lo, c.add(5), scale(3), scale(by: 7, v: 3))
let sum: u64 = 0
for v in grow { sum = sum + (v >> 1) }
print(sum, fixed[1] > grow[1], grow.length)
"#;

#[test]
fn u64_fields_arrays_parameters_and_literal_contexts() {
    let p = Project::new("u64-shapes");
    let out = success(p.run(SHAPES));
    assert_eq!(
        out,
        "[0, 9223372036854775808] [18446744073709551615, 9223372036854775807] \
         18446744073709551614 18446744073709551610 6 21\n\
         13835058055282163710 true 2\n"
    );
}

const EXPECTED: &str = "expected an in-range u64 integer";

const ERRORS: &[(&str, &str)] = &[
    (
        "const m: u64 = 18446744073709551615\nprint(m + 1)",
        "2:9: u64 overflow",
    ),
    ("print(u64(0) - 1)", "1:14: u64 underflow"),
    (
        "print(u64(1) * 18446744073709551615 * 2)",
        "1:37: u64 overflow",
    ),
    ("print(-u64(3))", "1:7: u64 underflow"),
    ("print(u64(-1))", EXPECTED),
    ("print(u64(18446744073709551616.0))", EXPECTED),
    ("print(u64(0.5))", EXPECTED),
    ("const n: u64 = -1", EXPECTED),
    ("const k = 7\nconst n: u64 = k", EXPECTED),
    ("fn f(a: u64) => a\nconst i = 4\nprint(f(i))", EXPECTED),
    (
        "const i = 3\nprint(u64(1) + i)",
        "u64 and i32 require an explicit conversion",
    ),
    (
        "print(u64(1) == i64(1))",
        "u64 and i64 require an explicit conversion",
    ),
    (
        "print(u64(1) + 1.5)",
        "u64 and f64 require an explicit conversion",
    ),
    (
        "print(u64(4) / 2)",
        "u64 and f64 require an explicit conversion",
    ),
    (
        "print(i32(u64(4294967296)))",
        "expected an in-range i32 integer",
    ),
    (
        "print(i64(u64(9223372036854775808)))",
        "expected an in-range i64 integer",
    ),
    ("print(u64(1) << 64)", "shift count must be in 0..63"),
    ("print(u64(1) % 0)", "remainder by zero"),
    (
        "print(9223372036854775808)",
        "1:7: integer literal outside i64 range",
    ),
    (
        "const n = 18446744073709551615",
        "1:11: integer literal outside i64 range",
    ),
    (
        "const n: u64 = 18446744073709551616",
        "integer literal outside i64 range",
    ),
    // Failed writes point at the assignment, not at the value.
    (
        "let a: u64[] = [1]\na[0] = -5",
        "2:1: expected an in-range u64 integer",
    ),
    (
        "let a: u64[] = [1]\na.push(-5)",
        "2:3: expected an in-range u64 integer",
    ),
    (
        "let a: u64[] = [1]\nconst i = 1\na[0] = i + 1",
        "3:1: expected an in-range u64 integer",
    ),
    (
        "let n: u64 = 1\nconst i = 2\nn = i",
        "3:1: expected an in-range u64 integer",
    ),
    (
        "fn f() { let n: u64 = 1; const i = 2; n = i }\nf()",
        "1:39: expected an in-range u64 integer",
    ),
    (
        "struct P { id: u64 }\nconst p = P { id: 1 }\nconst i = 2\np.id = i",
        "4:3: expected an in-range u64 integer",
    ),
    (
        "let a: u64[] = [1]\nconst i = 1\na[0] += i",
        "3:6: u64 and i32 require an explicit conversion",
    ),
    (
        "let a: u64[] = [1]\na[0] = 18446744073709551615",
        "2:8: integer literal outside i64 range",
    ),
];

// Errors name the operation and point at it. Values never wrap or truncate,
// and only literals adapt: every other mix needs an explicit conversion.
#[test]
fn u64_rejects_overflow_narrowing_and_implicit_mixing() {
    let p = Project::new("u64-errors");
    for &(source, message) in ERRORS {
        failure(p.run(source), message);
    }
}

const BYTES: &str = r#"import { readU64BE, readU64LE, toU64BE, toU64LE } from "std.bytes"
for v in [u64(0), u64(9223372036854775807), u64(9223372036854775808), u64(18446744073709551615), u64(81985529216486895)] {
    const be = toU64BE(v)
    const le = toU64LE(v)
    print(be, le, readU64BE(be, 0) == v, readU64LE(le, 0) == v)
}
print(readU64BE([0, 0, 1, 2, 3, 4, 5, 6, 7, 8], 2))
"#;

#[test]
fn u64_byte_order_round_trips_through_std_bytes() {
    let p = Project::new("u64-bytes");
    let out = success(p.run(BYTES));
    assert_eq!(
        out,
        "[0, 0, 0, 0, 0, 0, 0, 0] [0, 0, 0, 0, 0, 0, 0, 0] true true\n\
         [127, 255, 255, 255, 255, 255, 255, 255] [255, 255, 255, 255, 255, 255, 255, 127] true true\n\
         [128, 0, 0, 0, 0, 0, 0, 0] [0, 0, 0, 0, 0, 0, 0, 128] true true\n\
         [255, 255, 255, 255, 255, 255, 255, 255] [255, 255, 255, 255, 255, 255, 255, 255] true true\n\
         [1, 35, 69, 103, 137, 171, 205, 239] [239, 205, 171, 137, 103, 69, 35, 1] true true\n\
         72623859790382856\n"
    );
}

// A backend without u64 rejects the program before writing any output, at
// the first use or at the import of a standard u64 helper. Other standard
// helpers in the same module still build.
#[test]
fn backends_without_u64_reject_it_before_output() {
    let p = Project::new("u64-backends");
    let message =
        "u64 requires the VM or the JX backend for x86-64 Linux; this backend cannot build it";
    for (source, at) in [
        ("const a: u64 = 5\nprint(a + 1)", "main.jx:1:1: "),
        ("print(u64(3))", "main.jx:1:7: "),
        (
            "import { readU64BE } from \"std.bytes\"\nprint(readU64BE([1, 2, 3, 4, 5, 6, 7, 8], 0))",
            "main.jx:1:10: ",
        ),
    ] {
        p.write("main.jx", source);
        for backend in [
            &["--backend=rust"][..],
            &["--backend=jx", "--target=x86_64-windows"],
            &["--backend=jx", "--target=aarch64-linux"],
        ] {
            let mut args = vec!["build", "main.jx", "-o", "app"];
            args.extend(backend);
            failure(p.jx(&args), &format!("{at}{message}"));
            assert!(!p.0.join("app").exists());
        }
    }
    p.write(
        "main.jx",
        "import { readU32BE } from \"std.bytes\"\nprint(readU32BE([1, 2, 3, 4], 0))",
    );
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        success(super::machine::compile(&p));
        assert_eq!(success(p.app()), "16909060\n");
    }
}

// Nested arrays, records with u64 fields and arrays, JSON, deep equality,
// closures, compound assignments and conditionals with a literal branch.
const COMPOSITE: &str = r#"import { deepEqual } from "std.compare"
import { min, max } from "std.math"
struct Acc { id: u64, tags: u64[] }
const m: u64[][] = [[0, 1], [18446744073709551615]]
m[1].push(9223372036854775808)
print(m, m[1][1] - 1, String(m))
const a = Acc { id: u64(42), tags: [u64(7), u64(18446744073709551615)] }
print(a, JSON.stringify(a), JSON.stringify(m))
const big = u64(18446744073709551615)
const f = (x: u64) => x ^ big
print(f(u64(1)), f(0), min(big, u64(3)), max(big, u64(3)))
let total: u64 = 0
fn add(n: u64) { total = total + n }
add(5); add(u64(10))
print(total, deepEqual([u64(1), u64(2)], [u64(1), u64(2)]), deepEqual([u64(1)], [u64(2)]))
const fixed: [u64; 3] = [1, 2, 18446744073709551615]
fixed[0] += 4
fixed[1] = fixed[1] << 62
a.id += 1
a.tags[0] *= 3
print(fixed, a.id, a.tags[0], `${a.id}-${big}`)
let n: u64 = 3
n <<= 2
n |= 1
print(n, n > 12 ? n : u64(0), true ? 5 : n, f64(big), u64(1e19), u32(n))
"#;

// Writes after the declaration: variables, fields, elements and push read
// literals by the declared type. A literal next to a u64 element is a u64.
const WRITES: &str = r#"struct P { id: u64, xs: u64[] }
const top = u64(18446744073709551614)
const mixed = [1, 2, u64(3), 4]
print(mixed, mixed[0] + top, mixed[3] - u64(4))
fn around(x: u64) { const a = [1, x]; return a[0] + a[1] }
print(around(5), around(2 + 3), around(true ? 6 : 7))
let n: u64 = 1
fn set(c: bool) { n = 5; n = c ? 6 : n; n = 2147483647 + 1 }
set(true)
print(n + u64(1))
fn locals(p: P, c: bool) {
  let k: u64 = 1
  k = 5
  p.id = c ? 6 : p.id
  p.xs = [1, 2]
  p.xs[1] = 9
  return k + p.id + p.xs[0] + p.xs[1]
}
const p = P { id: 1, xs: [] }
print(locals(p, true), locals(p, false))
const held = [p]
held[0].id = 8
print(p.id + u64(1))
const rows: u64[][] = [[1]]
rows[0][0] = 7
rows.push([1, 2 + 3])
rows[0] = [...rows[1], 7]
rows[0].push(8)
print(rows, rows[0][3] + u64(1))
const wide: i64[] = [1]
wide[0] = 5
wide.push(6)
const small = [1, 2]
small[0] = 5
print(wide, small[0] + 1)
"#;

#[test]
fn u64_writes_and_mixed_arrays_adapt_literals() {
    let p = Project::new("u64-writes");
    assert_eq!(
        success(p.run(WRITES)),
        "[1, 2, 3, 4] 18446744073709551615 0\n6 6 7\n2147483649\n21 21\n\
         9\n[[1, 5, 7, 8], [1, 5]] 9\n[5, 6] 6\n"
    );
    // A closure adapts only an argument that is itself a literal, and an
    // array without a declared type keeps the value it is given.
    failure(
        p.run("const f = (a: u64) => a\nprint(f(3), f(1 + 2))"),
        "main.jx:2:13: expected an in-range u64 integer",
    );
    assert_eq!(
        success(p.run("const a = [u64(1), -2]\na[0] = 5\nprint(a, a[0] + 2147483642)")),
        "[5, -2] 2147483647\n"
    );
}

#[test]
fn u64_composite_shapes_on_the_vm() {
    let p = Project::new("u64-composite");
    assert_eq!(
        success(p.run(COMPOSITE)),
        "[[0, 1], [18446744073709551615, 9223372036854775808]] 9223372036854775807 \
         [[0, 1], [18446744073709551615, 9223372036854775808]]\n\
         Acc {id: 42, tags: [7, 18446744073709551615]} {\"id\":42,\"tags\":[7,18446744073709551615]} \
         [[0,1],[18446744073709551615,9223372036854775808]]\n\
         18446744073709551614 18446744073709551615 3 18446744073709551615\n\
         15 true false\n\
         [5, 9223372036854775808, 18446744073709551615] 43 21 43-18446744073709551615\n\
         13 13 5 18446744073709552000 10000000000000000000 13\n"
    );
}

// The JX backend for x86-64 Linux builds every program above, and the
// binary matches the VM: output, exit status, error message and position.
// A build error must match the VM's runtime error the same way.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn jx_backend_matches_the_vm_for_u64() {
    let p = Project::new("u64-aot");
    let programs = [RANGE, SHAPES, BYTES, COMPOSITE, WRITES];
    let errors = ERRORS.iter().map(|&(source, _)| source);
    for source in programs.into_iter().chain(errors) {
        let vm = p.run(source);
        let _ = std::fs::remove_file(p.0.join("app"));
        let built = super::machine::compile(&p);
        let aot = if built.status.success() {
            p.app()
        } else {
            built
        };
        let text = |o: &std::process::Output| {
            (
                o.status.success(),
                String::from_utf8_lossy(&o.stdout).into_owned(),
                String::from_utf8_lossy(&o.stderr).into_owned(),
            )
        };
        assert_eq!(text(&aot), text(&vm), "{source}");
    }
}

// The scalar JIT leaves a function that uses u64 to the VM and still
// compiles its neighbours.
#[test]
fn jit_leaves_u64_functions_to_the_vm() {
    let p = Project::new("u64-jit");
    p.write(
        "main.jx",
        "fn hot(n: i32): i32 { let s = 0; let i = 0; while i < n { s = s + i % 7; i = i + 1 }; return s }
fn wide(n: i32): i64 { let s = u64(0); let i = 0; while i < n { s = s + u64(i); i = i + 1 }; return i64(s) }
print(hot(100000), wide(100000))
",
    );
    let out = p.jx(&["run", "main.jx", "--jit", "--jit-stats"]);
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "299995 4999950000\n");
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "jit: compiled=1 calls=1\n"
    );
}
