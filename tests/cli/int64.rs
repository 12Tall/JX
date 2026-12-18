use super::{Project, failure, success};
use std::process::Output;

// Each program has one candidate. Call it once before the hot threshold
// and compare the entire diagnostic after removing only the statistics.
fn scalar(p: &Project, source: &str, calls: usize) -> Output {
    assert!(calls >= 2);
    p.write("main.jx", source);
    let reference = p.backends();
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    for (flag, expected) in [
        ("--jit", format!("jit: compiled=1 calls={calls}")),
        (
            "--jit-hot=2",
            format!(
                "jit: compiled=1 calls={} cold=1 declined=0 bytes=",
                calls - 1
            ),
        ),
    ] {
        let out = p.jx(&["run", "main.jx", flag, "--jit-stats"]);
        let stderr = std::str::from_utf8(&out.stderr).unwrap();
        let (stats, diagnostic) = stderr.split_once('\n').expect("missing JIT stats");
        if flag == "--jit" {
            assert_eq!(stats, expected, "{source}");
        } else {
            let bytes = stats
                .strip_prefix(&expected)
                .and_then(|n| n.parse::<usize>().ok());
            assert!(bytes.is_some_and(|n| n > 0), "{stats}: {source}");
        }
        assert_eq!(out.status, reference.status, "{flag}: {stderr}");
        assert_eq!(out.stdout, reference.stdout, "{flag}: {source}");
        assert_eq!(diagnostic.as_bytes(), reference.stderr, "{flag}: {source}");
    }
    reference
}

#[test]
fn mixed_width_arguments_and_returns_keep_all_bits() {
    let p = Project::new("int64-mixed");
    let source = r#"
        fn mix(x:i64,y:i32):i64 {
            if x < y { return x - y }
            const base: i64 = 2147483647 + 1
            return base + x + y
        }
        const tiny = -1
        const first = mix(tiny, 1)
        const wide = mix(2_147_483_647 + 1, -1)
        print(first, wide, mix(-4294967296, 1))
        print(wide == -1, wide > tiny, tiny < wide, wide != 4294967295)
        print(String(-9223372036854775808), `max=${9223372036854775807}`)
    "#;
    assert_eq!(
        success(scalar(&p, source, 3)),
        "-2 4294967295 -4294967297\nfalse true true false\n-9223372036854775808 max=9223372036854775807\n"
    );
}

#[test]
fn wide_values_survive_non_tail_compiled_calls() {
    let p = Project::new("int64-recursion");
    let source = r#"
        fn sum(n:i32, step:i64, x:i64):i64 {
            if n == 0 { return x }
            return step + sum(n-1, step, x)
        }
        print(sum(0,0,42))
        print(sum(8,4294967296,-1))
        print(sum(8,-4294967296,1))
    "#;
    assert_eq!(
        success(scalar(&p, source, 3)),
        "42\n34359738367\n-34359738367\n"
    );
}

#[test]
fn compiled_operations_handle_signed_extremes_and_large_shift_counts() {
    let p = Project::new("int64-compiled");
    let source = r#"
        fn op(x:i64,n:i64,k:i32):i64 {
            if k == 0 { return x << n }
            if k == 1 { return x >> n }
            if k == 2 { return x >>> n }
            if k == 3 { return x % n }
            if k == 4 { return ((x | n) ^ ~n) & x }
            return x * n
        }
        const lo = -9223372036854775808
        const hi = 9223372036854775807
        print(op(0,0,0), op(1,63,0), op(lo,63,1), op(lo,63,2))
        print(op(-8,1,2), op(lo,-1,3), op(-4294967297,3,3))
        print(op(hi,4611686018427387904,4), op(4294967296,-2,5))
    "#;
    assert_eq!(
        success(scalar(&p, source, 9)),
        "0 -9223372036854775808 -1 1\n9223372036854775804 0 -2\n4611686018427387904 -8589934592\n"
    );
}

#[test]
fn compiled_faults_preserve_prior_output_and_operator_location() {
    let p = Project::new("int64-traps");
    let shift = "shift count must be in 0..63";
    for (expr, args, first, col, error) in [
        ("x + n", "9223372036854775807,1", "9", 14, "i64 overflow"),
        ("x - n", "-9223372036854775808,1", "7", 14, "i64 overflow"),
        ("x * n", "3037000500,3037000500", "8", 14, "i64 overflow"),
        ("-x", "-9223372036854775808,0", "-8", 12, "i64 overflow"),
        ("x % n", "4294967296,0", "0", 14, "remainder by zero"),
        ("x << n", "1,64", "16", 14, shift),
        ("x >> n", "-1,-1", "4", 14, shift),
        ("x >>> n", "-1,4294967296", "4", 14, shift),
        (
            "i32(x)",
            "-2147483649,0",
            "8",
            12,
            "expected an in-range i32 integer",
        ),
    ] {
        let source = format!(
            "fn calc(x:i64,n:i64):i64 {{\n    return {expr}\n}}\nprint(calc(8,1))\nprint(calc({args}))"
        );
        let out = scalar(&p, &source, 2);
        assert_eq!(out.stdout, format!("{first}\n").as_bytes());
        failure(out, &format!("main.jx:2:{col}: {error}"));
    }
}

#[test]
fn literals_context_and_mixed_integer_operations_agree() {
    let p = Project::new("int64-values");
    p.write(
        "main.jx",
        r#"
        import { min, max } from "std.math"
        import { deepEqual } from "std.compare"
        struct Box { value: i64 }
        fn add(a: i64, b: i64): i64 => a + b
        const small = 2147483647
        const wide = 2_147_483_648
        const boxed = Box { value: 1 }
        const values: i64[] = [2, 3]
        const contextual: i64 = 2147483647 + 1
        const argument = add(2147483647 + 1, 0)
        print(small, wide, contextual, argument, add(boxed.value, values[0]))
        print(wide > small, wide == i64(2147483648), min(wide, 1), max(1, wide))
        print(deepEqual(values, [i64(2), i64(3)]))
    "#,
    );
    assert_eq!(
        success(p.backends()),
        "2147483647 2147483648 2147483648 2147483648 3\ntrue true 1 2147483648\ntrue\n"
    );
}

#[test]
fn array_growth_preserves_aliases_and_high_words() {
    let p = Project::new("int64-array");
    p.write("main.jx", r#"
        import { deepEqual } from "std.compare"
        const a:i64[] = [4294967297, -9223372036854775808]
        const alias = a
        print(a, deepEqual(a, [4294967297, -9223372036854775808]), deepEqual(a, [i64(1), -9223372036854775808]))
        for i in 0..2048 { alias.push(i + 4294967296) }
        a[0] += 4294967296
        print(alias == a, alias[0], a[1], a[1026], alias.pop(), a.length)
        const small:[i64;2] = [-1,2]
        const nested:i64[][] = [[9223372036854775807], [4294967297]]
        print(deepEqual(small,[-1,2]), deepEqual([-1,2],small), deepEqual(nested,[[9223372036854775807],[4294967297]]))
        print(nested, String(small))
    "#);
    assert_eq!(
        success(p.backends()),
        concat!(
            "[4294967297, -9223372036854775808] true false\n",
            "true 8589934593 -9223372036854775808 4294968320 4294969343 2049\n",
            "true true true\n[[9223372036854775807], [4294967297]] [-1, 2]\n"
        )
    );
}

#[test]
fn strict_context_inferred_array_writes_keep_the_vm_integer_width() {
    let p = Project::new("int64-inferred-width");
    // The VM replaces the element with an i32. A homogeneous i64 layout
    // would silently change the shift result or suppress the VM's trap.
    for (rhs, expr, error) in [
        ("-1", "xs[0]>>>1", None),
        ("2147483647", "xs[0]+1", Some("i32 overflow")),
        ("1", "xs[0]<<32", Some("shift count must be in 0..31")),
    ] {
        let vm = p.run(&format!("const xs=[i64(1)]\nxs[0]={rhs}\nprint({expr})"));
        if let Some(message) = error {
            assert!(vm.stdout.is_empty());
            failure(vm, &format!("main.jx:3:12: {message}"));
        } else {
            assert_eq!(success(vm), "2147483647\n");
        }
        p.rejects_build("main.jx:2:7: strict AOT expected I64, got I32");
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            failure(
                super::machine::compile(&p),
                "main.jx:2:7: JX backend: expected i64, got i32",
            );
            assert!(!p.0.join("app").exists());
        }
    }
}

#[test]
fn strict_context_unconstrained_aliases_and_rows_cannot_widen_writes() {
    let p = Project::new("int64-inferred-alias");
    let scalar = (
        "strict AOT expected I64, got I32",
        "JX backend: expected i64, got i32",
    );
    let dynamic = "strict AOT cannot prove the nested array constraint";
    for (source, (rust, _jx)) in [
        (
            "const xs=[i64(1)]\nconst small:i32=-1\nxs[0]=small\nprint(xs[0]>>>1)",
            scalar,
        ),
        (
            "const xs=[i64(1)]\nconst alias=xs\nalias[0]=-1\nprint(xs[0]>>>1)",
            scalar,
        ),
        (
            "const xs=[i64(1)]\nfn replace(a) { a[0]=-1; return 0 }\nreplace(xs)\nprint(xs[0]>>>1)",
            scalar,
        ),
        (
            "const xs:[i64;1]=[1]\nlet copy=xs\ncopy=[i64(1)]\ncopy[0]=-1\nprint(copy[0]>>>1)",
            scalar,
        ),
        (
            "const xs=[[i64(1)]]\nxs[0]=[-1]\nprint(xs[0][0]>>>1)",
            (
                "strict AOT expected Array(I64, 1), got Array(I32, 1)",
                "expected fixed i64 array, got fixed i32 array",
            ),
        ),
        (
            "const row:i64[]=[1]\nconst xs=[row]\nxs[0]=[-1]\nprint(xs[0][0]>>>1)",
            (dynamic, dynamic),
        ),
    ] {
        assert_eq!(success(p.run(source)), "2147483647\n", "{source}");
        p.rejects_build(rust);
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            failure(super::machine::compile(&p), _jx);
            assert!(!p.0.join("app").exists());
        }
    }
}

#[test]
fn strict_context_annotated_arrays_and_explicit_wide_updates_keep_high_bits() {
    let p = Project::new("int64-annotated-width");
    p.write(
        "main.jx",
        r#"
        const small:i32=-1
        const xs:[i64;1]=[1]
        const alias=xs
        alias[0]=small
        print(xs==alias,xs[0]>>>1)
        xs[0]=2147483647
        print(alias[0]+1,alias[0]<<32)
        const ys=[i64(1)]
        const typed:[i64;1]=ys
        typed[0]=-1
        print(typed==ys,ys[0]>>>1)
        const zs=[i64(1)]
        zs[0]=i64(small)
        print(zs[0]>>>1)
        zs[0]+=2
        print(zs[0]<<32)
        const rows:[[i64;1];1]=[[1]]
        const copy=rows
        fn set() { copy[0]=[-1]; return 0 }
        set()
        print(rows[0][0]>>>1)
    "#,
    );
    assert_eq!(
        success(p.backends()),
        concat!(
            "true 9223372036854775807\n2147483648 9223372032559808512\n",
            "true 9223372036854775807\n9223372036854775807\n4294967296\n",
            "9223372036854775807\n"
        )
    );
}

#[test]
fn fixed_array_replacements_evaluate_elements_before_converting_them() {
    let p = Project::new("int64-replace");
    let row = "const xs:[[i64;1];1]=[[1]]";
    for (setup, store, location) in [
        (row, "xs[0]=[2147483647+1]", "2:18: i32 overflow"),
        (row, "xs[0]=[1<<40]", "2:9: shift count must be in 0..31"),
        (
            "struct P{xs:[i64;1]}\nconst p=P{xs:[0]}",
            "p.xs=[2147483647+1]",
            "3:17: i32 overflow",
        ),
        (
            "const xs:[i64;1][]=[[1]]",
            "xs.push([2147483647+1])",
            "2:20: i32 overflow",
        ),
        (
            "let xs:[i64;1]=[0]",
            "xs=[2147483647+1]",
            "2:15: i32 overflow",
        ),
        (
            "let xs:[i64;1]=[0];",
            "[xs]=[[2147483647+1]]",
            "2:18: i32 overflow",
        ),
    ] {
        p.write("main.jx", &format!("{setup}\n{store}"));
        let out = p.backends();
        assert!(out.stdout.is_empty(), "{store}");
        failure(out, &format!("main.jx:{location}"));
    }
}

#[test]
fn fixed_array_local_rebinding_and_row_replacement_use_distinct_integer_contexts() {
    let p = Project::new("int64-rebind");
    p.write(
        "main.jx",
        r#"
fn f():i64 {
    let xs:[i64;1]=[0]
    xs=[2147483647+1]
    return xs[0]
}
const xs:[[i64;1];1]=[[1]]
xs[0]=[-1>>>1]
print(xs,f())
"#,
    );
    assert_eq!(success(p.backends()), "[[2147483647]] 2147483648\n");
}

#[test]
fn mixed_record_updates_preserve_adjacent_fields_and_compare_high_words() {
    let p = Project::new("int64-record");
    p.write(
        "main.jx",
        r#"
        import { deepEqual } from "std.compare"
        struct Pair { left:i32, a:i64, label:string, b:i64, right:i32 }
        const lo = -9223372036854775808
        const hi = 9223372036854775807
        const p = Pair{left:9, a:lo, label:"ok", b:hi, right:-7}
        const copy = Pair{left:9, a:lo, label:"ok", b:hi, right:-7}
        const alias = p
        print(deepEqual(p,copy), alias == p)
        alias.a += 4294967296
        alias.b = -1
        print(deepEqual(p,copy), p.left, p.a, p.label, p.b, p.right)
        print(p)
    "#,
    );
    assert_eq!(
        success(p.backends()),
        concat!(
            "true true\nfalse 9 -9223372032559808512 ok -1 -7\n",
            "Pair {left: 9, a: -9223372032559808512, label: ok, b: -1, right: -7}\n"
        )
    );
}

#[test]
fn conversions_round_and_check_ranges() {
    let p = Project::new("int64-conversions");
    p.write(
        "main.jx",
        "print(i64(1), i32(i64(2147483647)), f64(9007199254740993), i64(42.0));",
    );
    assert_eq!(success(p.backends()), "1 2147483647 9007199254740992 42\n");
    let source = "fn convert(x:i64):i64 => i64(f64(x))\nprint(convert(0), convert(-9223372036854775808), convert(9007199254740993))";
    assert_eq!(
        success(scalar(&p, source, 3)),
        "0 -9223372036854775808 9007199254740992\n"
    );

    for (source, message) in [
        (
            "print(i32(2147483648));",
            "expected an in-range i32 integer",
        ),
        ("print(i64(1.5));", "expected an in-range i64 integer"),
        ("print(i64(0.0 / 0.0));", "expected an in-range i64 integer"),
        ("print(i64(1e300));", "expected an in-range i64 integer"),
        (
            "print(i64(9223372036854775808.0));",
            "expected an in-range i64 integer",
        ),
    ] {
        p.write("main.jx", source);
        failure(p.backends(), message);
    }
}

#[test]
fn checked_arithmetic_remainder_and_shifts_agree() {
    let p = Project::new("int64-ops");
    p.write(
        "main.jx",
        r#"
        const min = -9223372036854775808
        print(min % -1)
        print(i64(1) << 0, i64(1) << 63, i64(-8) >> 1, i64(-8) >>> 1)
    "#,
    );
    assert_eq!(
        success(p.backends()),
        "0\n1 -9223372036854775808 -4 9223372036854775804\n"
    );

    for (source, message) in [
        ("print(9223372036854775807 + 1);", "i64 overflow"),
        ("print(-9223372036854775808 - 1);", "i64 overflow"),
        ("print(3037000500 * 3037000500);", "i64 overflow"),
        ("print(-i64(-9223372036854775808));", "i64 overflow"),
        ("print(i64(1) % 0);", "remainder by zero"),
        ("print(i64(1) << 64);", "shift count must be in 0..63"),
        ("print(i64(1) << -1);", "shift count must be in 0..63"),
    ] {
        p.write("main.jx", source);
        failure(p.backends(), message);
    }
}

#[test]
fn overflow_diagnostics_keep_code_and_position() {
    let p = Project::new("int64-diagnostics");
    p.write("main.jx", "print(9223372036854775807 + 1);");
    let diagnostic = r#""line":1,"column":27,"code":"JX1006","message":"i64 overflow""#;
    failure(p.jx(&["--diagnostic=json", "run", "main.jx"]), diagnostic);
    for backend in [
        "--aot=strict",
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        "--backend=jx",
    ] {
        success(p.jx(&[
            "--diagnostic=json",
            "build",
            "main.jx",
            backend,
            "-o",
            "app",
        ]));
        failure(p.app(), diagnostic);
        std::fs::remove_file(p.0.join("app")).unwrap();
    }
}

#[test]
fn invalid_literals_and_float_mixing_are_rejected() {
    let p = Project::new("int64-errors");
    let range = "integer literal outside i64 range";
    let narrow = "expected an in-range i32 integer";
    let mixed = "i64 and f64 require an explicit conversion";
    for (source, message) in [
        ("print(9223372036854775808);", range),
        ("print(-9223372036854775809);", range),
        ("const wide = 2147483648; const narrow: i32 = wide;", narrow),
        ("const n: i32 = i64(1);", narrow),
        ("print(i64(1) + 1.0);", mixed),
        ("print(i64(1) == 1.0);", mixed),
        ("print(1.0 != i64(1));", mixed),
        ("print(i64(4) / 2);", mixed),
    ] {
        failure(p.run(source), message);
        p.rejects_build(message);
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            failure(super::machine::compile(&p), message);
            assert!(!p.0.join("app").exists());
        }
    }
}
