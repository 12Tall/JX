//! Float arrays are outside strict Rust AOT. Compare the isolated ELF
//! directly to the VM, and require call counters for machine-code coverage.
use super::*;

fn compare_elf(name: &str, source: &str, expected: &str) -> Project {
    let p = Project::new(name);
    assert_eq!(success(p.run(source)), expected);
    success(compile(&p));
    assert_eq!(success(p.app()), expected);
    p
}

#[test]
fn display_snapshots_and_structural_comparison_keep_ieee_semantics() {
    compare_elf(
        "jx-float-array-display",
        r#"
        import {deepEqual} from 'std.compare'
        const a:f64[]=[-0.0, 1.0000000000000002, 1/0, -1/0, 0/0]
        const b:[f64;2]=[0.0, 1]
        const rows:f64[][]=[a,[]]
        const snapshot=String(a)
        print(a, 1/a[0], a[4]!=a[4])
        print(deepEqual(a,a), deepEqual(a,[-0.0, 1.0000000000000002, 1/0, -1/0, 0/0]))
        print(deepEqual(b,[-0.0,1.0]),deepEqual(b,[0,1]),deepEqual([0,1],b))
        a[0]=1.25
        print(snapshot, rows)
    "#,
        concat!(
            "[0, 1.0000000000000002, Infinity, -Infinity, NaN] -Infinity true\n",
            "false false\ntrue true true\n",
            "[0, 1.0000000000000002, Infinity, -Infinity, NaN] ",
            "[[1.25, 1.0000000000000002, Infinity, -Infinity, NaN], []]\n",
        ),
    );
}

#[test]
fn growth_across_pages_preserves_returned_alias_and_sign_bits() {
    compare_elf(
        "jx-float-array-growth",
        r#"
        fn extend(a:f64[],n:i32):f64[] {
            for i in 0..n { a.push(i+0.125) }
            return a
        }
        const a:f64[]=[-0.0]
        const b=extend(a,4097)
        b[1]+=b.pop()
        print(a==b,a.length,1/a[0],a[1],a[4096],a.pop(),b.length)
        b.push(-1/0)
        print(a.pop(),a.length)
    "#,
        "true 4097 -Infinity 4096.25 4095.125 4095.125 4096\n-Infinity 4096\n",
    );
}

#[test]
fn bounded_local_mutation_runs_as_machine_code_after_warmup() {
    let expected = "0.5 -Infinity Infinity NaN 2.75\n";
    let p = compare_elf(
        "jx-float-array-local",
        r#"
        fn local(x:f64, n:i32):f64 {
            const a:f64[]=[x,0.5]
            const alias=a
            alias.push(x)
            a[1]+=0.25
            const tail=a.pop()
            if n == 0 { return 1/alias[0] }
            if n == 1 { return tail }
            return alias[1] + a.length
        }
        print(local(2.0,0),local(-0.0,0),local(1/0,1),local(0/0,1),local(0.0,2))
    "#,
        expected,
    );
    for (flag, stats) in [
        ("--jit", "compiled=1 calls=5"),
        (
            "--jit-hot=2",
            "compiled=1 calls=4 cold=1 declined=0 bytes=4096",
        ),
    ] {
        let out = isolated(&p, &["run", "main.jx", flag, "--jit-stats"]);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, expected.as_bytes());
        assert_eq!(out.stderr, format!("jit: {stats}\n").as_bytes());
    }
}

#[test]
fn frame_budget_includes_the_length_and_each_push() {
    // The length uses four bytes and the parameter uses eight. At 125
    // initial values the extra push fits, but 126 + 1 would exceed 1024.
    for n in [125, 126] {
        let values = vec!["x"; n].join(",");
        let source = format!(
            "fn f(x:f64):f64 {{ const a:f64[]=[{values}]; a.push(x);return a[{n}]}}\nprint(f(2.5), f(-1.75), f(1/0))"
        );
        let expected = "2.5 -1.75 Infinity\n";
        let p = compare_elf("jx-float-array-capacity", &source, expected);
        for flag in ["--jit", "--jit-hot=2"] {
            let out = isolated(&p, &["run", "main.jx", flag, "--jit-stats"]);
            assert!(out.status.success(), "{out:?}");
            assert_eq!(out.stdout, expected.as_bytes());
            let stats = match (n, flag) {
                (125, "--jit") => "compiled=1 calls=3",
                (125, _) => "compiled=1 calls=2 cold=1 declined=0 bytes=4096",
                (_, "--jit") => "compiled=0 calls=0",
                _ => "compiled=0 calls=0 cold=1 declined=1 bytes=0",
            };
            assert_eq!(out.stderr, format!("jit: {stats}\n").as_bytes());
        }
    }
}

#[test]
fn cross_frame_aliases_and_unbounded_growth_fall_back_to_vm() {
    let expected = "4.5 6.5 0.5 4096.5\n";
    let p = compare_elf(
        "jx-float-array-fallback",
        r#"
        fn inc(a:f64[]):f64 {
            a.push(0.75)
            a[0]+=a.pop()
            return a[0]
        }
        fn borrowed(x:f64):f64 {
            const a:f64[]=[x]
            return inc(a) + a[0]
        }
        fn grow(n:i32):f64 {
            const a:f64[]=[]
            for i in 0..n { a.push(i+0.5) }
            return a.pop()
        }
        print(borrowed(1.5), borrowed(2.5),grow(1),grow(4097))
    "#,
        expected,
    );
    for flag in ["--jit", "--jit-hot=2"] {
        let out = isolated(&p, &["run", "main.jx", flag, "--jit-stats"]);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, expected.as_bytes());
        assert!(
            out.stderr.starts_with(b"jit: compiled=0 calls=0"),
            "{out:?}"
        );
    }
}

#[test]
fn compiled_index_and_pop_errors_keep_first_location() {
    scalar_leaf_fault(
        "jx-float-array-write",
        r#"fn read(i:i32):f64 {
    const a:f64[]=[-0.0, 3.25]
    const b=a
    b[i]+=0.5
    return a[i]
}
print(read(1))
print(read(0))
print(read(2))"#,
        b"3.75\n0.5\n",
        "4:8: index out of bounds",
        "compiled=1 calls=3",
        "compiled=1 calls=2 cold=1 declined=0 bytes=4096",
    );
    scalar_leaf_fault(
        "jx-float-array-index",
        "fn f(i:i32):f64 {\n    const a:f64[]=[1.25]\n    return a[i]\n}\nprint(f(0))\nprint(f(-1))",
        b"1.25\n",
        "3:15: index out of bounds",
        "compiled=1 calls=2",
        "compiled=1 calls=1 cold=1 declined=0 bytes=4096",
    );
    scalar_leaf_fault(
        "jx-float-array-pop",
        r#"fn take(clear:bool):f64 {
    const a:f64[]=[-0.0]
    const b=a
    if clear { b.pop() }
    return 1/a.pop()
}
print(take(false))
print(take(true))"#,
        b"-Infinity\n",
        "5:16: cannot pop an empty array",
        "compiled=1 calls=2",
        "compiled=1 calls=1 cold=1 declined=0 bytes=4096",
    );
}

#[test]
fn failed_store_after_rhs_pop_unwinds_each_scope_once() {
    scalar_leaf_fault(
        "jx-float-array-cleanup",
        r#"fn fail(a:f64[]):f64 {
    defer print("defer",a)
    errdefer print("errdefer",a)
    a[0]+=a.pop()
    return a[0]
}
const b:f64[]=[1.75]
defer print("outer",b)
print(fail(b))"#,
        b"errdefer []\ndefer []\nouter []\n",
        "4:5: index out of bounds",
        "compiled=0 calls=0",
        "compiled=0 calls=0 cold=0 declined=0 bytes=0",
    );
}
