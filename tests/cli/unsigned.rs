//! Checked unsigned conversions and byte order at the public CLI boundary.
use super::*;

fn with_jit(p: &Project, source: &str) -> Output {
    p.write("main.jx", source);
    let reference = p.backends();
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    for flag in ["--jit", "--jit-hot=2"] {
        let out = p.jx(&["run", "main.jx", flag]);
        assert_eq!(out.status, reference.status, "{flag}: {out:?}");
        assert_eq!(out.stdout, reference.stdout, "{flag}: {source}");
        assert_eq!(out.stderr, reference.stderr, "{flag}: {source}");
    }
    reference
}

#[test]
fn bounds_preserve_exact_values_and_result_widths() {
    let p = Project::new("unsigned-bounds");
    let source = r#"
        fn byte(x:i64):i32 => u8(x)
        fn half(x:i32):i32 => u16(x)
        fn word(x:i64):i64 => u32(x)
        print(byte(0), byte(128), byte(255))
        print(half(0), half(32768), half(65535))
        print(word(0), word(2147483648), word(4294967295))
        print(u8(255)+1, u16(65535)+1, u32(4294967295)+1)
        print(u8(1)<<31, u16(1)<<31, u32(1)<<32)
        print(u8(-0.0), u16(65535.0), u32(4294967295.0))
        print(u8(u32(255)), u16(i64(65535)), u32(i32(42)))
    "#;
    assert_eq!(
        success(with_jit(&p, source)),
        concat!(
            "0 128 255\n0 32768 65535\n0 2147483648 4294967295\n",
            "256 65536 4294967296\n-2147483648 -2147483648 4294967296\n",
            "0 65535 4294967295\n255 65535 42\n"
        )
    );
}

#[test]
fn out_of_range_integers_never_wrap() {
    let p = Project::new("unsigned-integer-errors");
    for (name, input) in [
        ("u8", "-1"),
        ("u8", "256"),
        ("u8", "4294967297"),
        ("u16", "-1"),
        ("u16", "65536"),
        ("u16", "-9223372036854775808"),
        ("u32", "-1"),
        ("u32", "4294967296"),
        ("u32", "9223372036854775807"),
    ] {
        p.write("main.jx", &format!("print({name}({input}))"));
        let out = p.backends();
        assert!(out.stdout.is_empty(), "{name}({input})");
        failure(
            out,
            &format!("main.jx:1:7: expected an in-range {name} integer"),
        );
    }
}

#[test]
fn fractional_nonfinite_and_oversize_float_inputs_are_rejected() {
    let p = Project::new("unsigned-float-errors");
    for (name, input) in [
        ("u8", "0.5"),
        ("u8", "-0.5"),
        ("u8", "0.0/0.0"),
        ("u16", "65535.5"),
        ("u16", "1.0/0.0"),
        ("u32", "4294967296.0"),
        ("u32", "1e300"),
    ] {
        p.write("main.jx", &format!("print({name}({input}))"));
        failure(
            p.backends(),
            &format!("main.jx:1:7: expected an in-range {name} integer"),
        );
    }
}

#[test]
fn arguments_are_lazy_evaluated_once_and_checked_before_cleanup() {
    let p = Project::new("unsigned-order");
    let source = r#"fn mark(n:i32):i32 { print("mark",n); return n }
fn checked(n:i32):i32 => u8(mark(n))
defer print("done")
errdefer print("rollback")
print(true ? checked(42) : checked(-1))
print(checked(256))"#;
    let out = with_jit(&p, source);
    assert_eq!(out.stdout, b"mark 42\n42\nmark 256\nrollback\ndone\n");
    failure(out, "main.jx:2:26: expected an in-range u8 integer");
}

#[test]
fn compiled_scalar_failure_keeps_the_conversion_site() {
    let p = Project::new("unsigned-hot");
    let source = "fn word(x:i64):i64 => u32(x)\nprint(word(0))\nprint(word(4294967295))\nprint(word(4294967296))";
    let out = with_jit(&p, source);
    assert_eq!(out.stdout, b"0\n4294967295\n");
    failure(out, "main.jx:1:23: expected an in-range u32 integer");
}

#[test]
fn little_and_big_endian_bytes_round_trip_without_sign_extension() {
    let p = Project::new("unsigned-endian");
    let source = r#"
        fn pack(a:i32,b:i32,c:i32,d:i32):i64 {
            return u32((u32(a)<<24) | (b<<16) | (c<<8) | d)
        }
        const n = u32(2309737967)
        const a = u8((n>>24)&255)
        const b = u8((n>>16)&255)
        const c = u8((n>>8)&255)
        const d = u8(n&255)
        const be = [a,b,c,d]
        const le = [d,c,b,a]
        print(be,le)
        print(pack(be[0],be[1],be[2],be[3]),pack(le[3],le[2],le[1],le[0]))
        print(u16((be[0]<<8)|be[1]), u16(le[0]|(le[1]<<8)))
    "#;
    assert_eq!(
        success(with_jit(&p, source)),
        "[137, 171, 205, 239] [239, 205, 171, 137]\n2309737967 2309737967\n35243 52719\n"
    );
}

#[test]
fn declarations_and_imports_shadow_conversions() {
    let p = Project::new("unsigned-shadow");
    p.write("lib.jx", "export fn identity(n:i32):i32 => n");
    let source = r#"
        import {identity as u16} from "./lib"
        fn u8(n:i32):i32 => n+1
        fn apply(x:i32):i32 => u8(x)+u16(-1)
        print(apply(256), apply(-2), u32(3))
    "#;
    assert_eq!(success(with_jit(&p, source)), "256 -2 3\n");
}

#[test]
fn inherited_defaults_resolve_conversions_in_the_declaring_module() {
    let p = Project::new("unsigned-inherited");
    p.write(
        "base.jx",
        "fn u16(n:i32):i32 => n+1\nexport class Parent(x:i32=u8(255),y:i32=u16(65536))",
    );
    let source = r#"
        import { Parent } from "./base"
        fn u8(n:i32):i32 => -1
        class Child : Parent
        const child = Child()
        print(child.x,child.y,u8(255),u16(42))
    "#;
    assert_eq!(success(with_jit(&p, source)), "255 65537 -1 42\n");
}

#[test]
fn arity_non_numbers_and_non_callable_shadows_are_rejected() {
    let p = Project::new("unsigned-invalid");
    for (source, expected) in [
        ("u8()", "u8 expects one argument"),
        ("u16(1,2)", "u16 expects one argument"),
        ("u32(x:1)", "u32 does not accept named arguments"),
        (
            "fn f(u8:i32):i32=>u8(1)\nprint(f(2))",
            "'u8' is not callable",
        ),
    ] {
        failure(p.run(source), expected);
        p.rejects_build(expected);
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        failure(machine::compile(&p), expected);
    }
    for invalid in ["true", "'1'"] {
        failure(
            p.run(&format!("u8({invalid})")),
            "expected an in-range u8 integer",
        );
        p.rejects_build("numeric conversion expects a number");
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        failure(machine::compile(&p), "numeric conversion expects a number");
    }
}

// Dynamic object values are supported by the VM and standalone ELF.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn dynamic_property_conversion_checks_the_current_value() {
    let p = Project::new("unsigned-property");
    let source = r#"const obj={x:255}
const alias=obj
print(u8(obj.x))
alias.x=65535.0
print(u16(obj.x))
alias.x=4294967295
print(u32(obj.x))
alias.x=1.5
print(u8(obj.x))"#;
    let vm = p.run(source);
    assert_eq!(vm.stdout, b"255\n65535\n4294967295\n");
    assert_eq!(vm.stderr, b"main.jx:9:7: expected an in-range u8 integer\n");
    assert_eq!(vm.status.code(), Some(1));
    success(p.jx(&["build", "main.jx", "-o", "app"]));
    let app = p.app();
    assert_eq!(app.status, vm.status);
    assert_eq!(app.stdout, vm.stdout);
    assert_eq!(app.stderr, vm.stderr);
}
