//! Check the public std.math contracts through the VM and both AOT targets.
use super::*;

fn checked(p: &Project, source: &str) -> Output {
    p.write("main.jx", source);
    success(p.jx(&["check", "main.jx"]));
    p.backends()
}

// General f64 signatures and arithmetic exceed the Rust backend's subset.
fn floating(p: &Project, source: &str, expected: &str) {
    p.write("main.jx", source);
    success(p.jx(&["check", "main.jx"]));
    p.rejects_build("strict AOT");
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    check_float_elf(&p.0, expected);
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    assert_eq!(success(p.run(source)), expected);
}

#[test]
fn example_scales_and_bounds_a_vector() {
    let p = Project::new("math-example");
    let src = include_str!("../../examples/math.jx");
    assert_eq!(success(checked(&p, src)), "62 12\n100 0\n");
}

#[test]
fn absolute_and_clamp_preserve_numeric_widths() {
    let p = Project::new("math-width");
    let src = r#"
        import { abs as magnitude, clamp as bound } from "std.math"
        fn abs(x:i32) => x + 1
        fn wide(x:i64) => magnitude(x)
        const top = magnitude(-9223372036854775807)
        const bottom = bound(-9223372036854775808, -9223372036854775808, 0)
        const half = magnitude(f64(-0.5))
        print(abs(-2), magnitude(0), magnitude(-2147483647), magnitude(-1) << 31)
        print(wide(-2147483648), bottom, top)
        print(bound(-2,0,9), bound(5,0,9), bound(11,0,9), bound(4,-3,-3))
        print(bound(1,i64(0),5) << 32, bound(2,0,i64(3)) << 32)
        print(bound(2,0,f64(0.25)), bound(-1,f64(0.75),1), bound(f64(-5.5),-1,1), bound(half,-1,1))
    "#;
    assert_eq!(
        success(checked(&p, src)),
        concat!(
            "-1 0 2147483647 -2147483648\n",
            "2147483648 -9223372036854775808 9223372036854775807\n",
            "0 5 9 -3\n4294967296 8589934592\n0.25 0.75 -1 0.5\n"
        )
    );
}

#[test]
fn overflow_and_invalid_bounds_run_cleanup() {
    let p = Project::new("math-overflow");
    for (call, error) in [
        ("abs(-2147483648)", "i32 overflow"),
        ("abs(-9223372036854775808)", "i64 overflow"),
        ("clamp(3,4,2)", "invalid clamp bounds"),
        ("clamp(3,4294967296,2)", "invalid clamp bounds"),
        ("clamp(0,f64(2.5),f64(1.5))", "invalid clamp bounds"),
        ("clamp(0,f64(0.0/0.0),1)", "invalid clamp bounds"),
        ("clamp(0,1,f64(0.0/0.0))", "invalid clamp bounds"),
    ] {
        let src = format!(
            "import {{abs, clamp}} from 'std.math'\ndefer print(1)\nerrdefer print(2)\nprint({call})"
        );
        let out = checked(&p, &src);
        assert_eq!(out.stdout, b"2\n1\n", "{call}");
        failure(out, &format!("main.jx:4:7: {error}"));
    }
}

// Reuse one call site as both the value and its limits change type.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn dynamic_math_observes_aliased_values_and_bounds() {
    let p = Project::new("math-dynamic");
    let src = r#"import {abs as mag, clamp as bound} from "std.math"
const box = {x:-3, low:-2, high:0}
const alias = box
for i in 0..5 {
    if i == 1 { alias.x=-4294967296; alias.low=-3000000000 }
    if i == 2 { alias.x=2.5; alias.low=-1; alias.high=1.25 }
    if i == 3 { alias.x=-0.0; print(1/mag(box.x)) }
    if i == 4 { alias.low=i64(-1) }
    print(mag(box.x), bound(box.x, box.low, box.high))
}"#;
    let vm = p.run(src);
    assert_eq!(
        vm.stdout,
        b"3 -2\n4294967296 -3000000000\n2.5 1.25\nInfinity\n0 0\n"
    );
    assert_eq!(
        vm.stderr,
        b"main.jx:9:23: i64 and f64 require an explicit conversion\n"
    );
    assert_eq!(vm.status.code(), Some(1));
    success(p.jx(&["check", "main.jx"]));
    success(machine::compile(&p));
    let app = p.app();
    assert_eq!(app.status, vm.status);
    assert_eq!(app.stdout, vm.stdout);
    assert_eq!(app.stderr, vm.stderr);
}

#[test]
fn arguments_run_once_in_order_and_defer_captures_values() {
    let p = Project::new("math-order");
    let src = r#"import {abs, clamp, sqrt} from "std.math"
fn mark(x:i32):i32 { print(x); return x }
let n:i64 = -9223372036854775808
defer print("end")
errdefer print("error")
defer abs(n)
n = 3
defer clamp(1, 0, n)
defer sqrt(mark(9))
print(clamp(mark(7), mark(-1), mark(3)))
print(true ? abs(mark(-8)) : abs(-2147483648))
"#;
    let out = checked(&p, src);
    assert_eq!(out.stdout, b"9\n7\n-1\n3\n3\n-8\n8\nerror\nend\n");
    failure(out, "main.jx:6:7: i64 overflow");
}

#[test]
fn classification_observes_sign_exponent_and_mantissa() {
    let p = Project::new("math-classes");
    let src = r#"
        import {isNaN, isInfinite, isFinite, isNegativeZero, isNormal, isSubnormal} from "std.math"
        fn show(x:f64):i32 {
            print(isFinite(x), isNormal(x), isSubnormal(x), isInfinite(x), isNaN(x), isNegativeZero(x))
            return 0
        }
        show(0.0)
        show(-0.0)
        show(-5e-324)
        show(2.225073858507201e-308)
        show(2.2250738585072014e-308)
        show(-1.7976931348623157e308)
        show(1.0/0.0)
        show(-1.0/0.0)
        show(0.0/0.0)
        print(isFinite(-1), isNormal(0), isNaN(1))
    "#;
    floating(
        &p,
        src,
        concat!(
            "true false false false false false\ntrue false false false false true\n",
            "true false true false false false\ntrue false true false false false\n",
            "true true false false false false\ntrue true false false false false\n",
            "false false false true false false\nfalse false false true false false\n",
            "false false false false true false\ntrue false false\n"
        ),
    );
}

#[test]
fn rounding_handles_ties_neighbors_and_signed_zero() {
    let p = Project::new("math-round");
    let src = r#"
        import {floor, ceil, round, trunc, isNegativeZero} from "std.math"
        fn show(x:f64):i32 {
            print(floor(x), ceil(x), trunc(x), round(x), isNegativeZero(round(x)))
            return 0
        }
        show(-2.5)
        show(2.5)
        show(-1.5)
        show(1.5)
        show(-0.5000000000000001)
        show(-0.5)
        show(-0.49999999999999994)
        show(0.49999999999999994)
        show(0.5)
        show(0.5000000000000001)
        show(-5e-324)
        show(5e-324)
        show(4503599627370495.5)
        show(-4503599627370495.5)
        show(4503599627370497.0)
        show(1.0/0.0)
        show(-1.0/0.0)
        show(0.0/0.0)
        print(1/floor(-0.0), 1/ceil(-0.5), 1/trunc(-0.5), 1/round(-0.0))
        print(floor(1), ceil(2), trunc(3), round(4))
    "#;
    floating(
        &p,
        src,
        concat!(
            "-3 -2 -2 -2 false\n2 3 2 2 false\n-2 -1 -1 -2 false\n1 2 1 2 false\n-1 0 0 -1 false\n",
            "-1 0 0 0 true\n-1 0 0 0 true\n0 1 0 0 false\n0 1 0 0 false\n0 1 0 1 false\n",
            "-1 0 0 0 true\n0 1 0 0 false\n",
            "4503599627370495 4503599627370496 4503599627370495 4503599627370496 false\n",
            "-4503599627370496 -4503599627370495 -4503599627370495 -4503599627370496 false\n",
            "4503599627370497 4503599627370497 4503599627370497 4503599627370497 false\n",
            "Infinity Infinity Infinity Infinity false\n-Infinity -Infinity -Infinity -Infinity false\n",
            "NaN NaN NaN NaN false\n-Infinity -Infinity -Infinity -Infinity\n1 2 3 4\n"
        ),
    );
}

#[test]
fn square_root_and_float_bounds_preserve_special_values() {
    let p = Project::new("math-sqrt-bounds");
    let src = r#"
        import {sqrt, clamp, abs, isNegativeZero, isNaN} from "std.math"
        const inf = 1.0/0.0
        const nan = 0.0/0.0
        print(sqrt(4), sqrt(2.0), sqrt(-1), sqrt(-inf), sqrt(inf))
        print(sqrt(5e-324) == 2.2227587494850775e-162, sqrt(1.7976931348623157e308) == 1.3407807929942596e154)
        print(isNegativeZero(sqrt(-0.0)), isNegativeZero(abs(-0.0)), abs(-inf), isNaN(abs(nan)))
        print(clamp(inf, -1, 2), clamp(-inf, -1, inf), isNaN(clamp(nan, -1, 1)))
        print(1/clamp(-0.0, 0.0, 1), 1/clamp(0.0, -1, -0.0), 1/clamp(-1.0, -0.0, 1))
    "#;
    floating(
        &p,
        src,
        concat!(
            "2 1.4142135623730951 NaN NaN Infinity\ntrue true\n",
            "true false Infinity true\n2 -1 true\n-Infinity Infinity -Infinity\n"
        ),
    );
}

#[test]
fn aliases_enforce_arity_and_numeric_domains() {
    let p = Project::new("math-signatures");
    for (expr, message) in [
        ("limit(1, 2)", "clamp expects three arguments"),
        ("absolute(x: 1)", "abs does not accept named arguments"),
        ("root()", "sqrt expects one argument"),
        (
            "limit(f64(1), 0, i64(3))",
            "i64 and f64 require an explicit conversion",
        ),
        ("root(i64(4))", "i64 and f64 require an explicit conversion"),
    ] {
        let source = format!(
            "import {{abs as absolute, clamp as limit, sqrt as root}} from 'std.math'\nprint({expr})"
        );
        failure(p.run(&source), message);
        p.rejects_build(message);
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        failure(machine::compile(&p), message);
    }
}

#[test]
fn explicit_float_inputs_keep_the_same_display_in_all_backends() {
    let p = Project::new("math-explicit");
    let src = r#"
        import {ceil, floor, round, sqrt, trunc, isNegativeZero, isFinite, isInfinite, isNaN, isSubnormal, isNormal} from "std.math"
        const z = round(f64(-0.5))
        const inf = sqrt(f64(1.0/0.0))
        const negative = trunc(f64(-1.0/0.0))
        const nan = sqrt(-1)
        print(isNegativeZero(z),isFinite(inf),isInfinite(negative),isNaN(nan))
        print(isSubnormal(f64(-5e-324)), isNormal(f64(2.2250738585072014e-308)))
        print(round(f64(1.5)), round(f64(2.5)), ceil(f64(-0.2)), floor(f64(-0.2)))
        print(z, inf, negative, nan)
        print(String(z), String(inf), String(negative), String(nan))
        print(`${z} ${inf} ${negative} ${nan}`)
        defer print(z, inf, negative, nan)
    "#;
    assert_eq!(
        success(checked(&p, src)),
        format!(
            "true false true true\ntrue true\n2 2 0 -1\n{}",
            "0 Infinity -Infinity NaN\n".repeat(4)
        )
    );
}
