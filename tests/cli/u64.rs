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

#[test]
fn u64_fields_arrays_parameters_and_literal_contexts() {
    let p = Project::new("u64-shapes");
    let out = success(p.run(
        r#"struct Pair { lo: u64, hi: u64 }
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
"#,
    ));
    assert_eq!(
        out,
        "[0, 9223372036854775808] [18446744073709551615, 9223372036854775807] \
         18446744073709551614 18446744073709551610 6 21\n\
         13835058055282163710 true 2\n"
    );
}

// Errors name the operation and point at it. Values never wrap or truncate,
// and only literals adapt: every other mix needs an explicit conversion.
#[test]
fn u64_rejects_overflow_narrowing_and_implicit_mixing() {
    let p = Project::new("u64-errors");
    let expected = "expected an in-range u64 integer";
    for (source, message) in [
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
        ("print(u64(-1))", expected),
        ("print(u64(18446744073709551616.0))", expected),
        ("print(u64(0.5))", expected),
        ("const n: u64 = -1", expected),
        ("const k = 7\nconst n: u64 = k", expected),
        ("fn f(a: u64) => a\nconst i = 4\nprint(f(i))", expected),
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
    ] {
        failure(p.run(source), message);
    }
}

#[test]
fn u64_byte_order_round_trips_through_std_bytes() {
    let p = Project::new("u64-bytes");
    let out = success(p.run(
        r#"import { readU64BE, readU64LE, toU64BE, toU64LE } from "std.bytes"
for v in [u64(0), u64(9223372036854775807), u64(9223372036854775808), u64(18446744073709551615), u64(81985529216486895)] {
    const be = toU64BE(v)
    const le = toU64LE(v)
    print(be, le, readU64BE(be, 0) == v, readU64LE(le, 0) == v)
}
print(readU64BE([0, 0, 1, 2, 3, 4, 5, 6, 7, 8], 2))
"#,
    ));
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

// Until a backend supports u64 it rejects the program before writing any
// output, at the first use or at the import of a standard u64 helper. Other
// standard helpers in the same module still build.
#[test]
fn backends_without_u64_reject_it_before_output() {
    let p = Project::new("u64-backends");
    let message = "u64 is supported by the VM only; this backend cannot build it";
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
            &[][..],
            &["--backend=rust"],
            &["--backend=jx", "--target=x86_64-windows"],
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
