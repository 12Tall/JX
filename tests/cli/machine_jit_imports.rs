//! Count entries from the VM. A compiled call inside the same graph does
//! not cross that boundary again, even when it targets another module.
use super::*;

fn compare(
    p: &Project,
    source: &str,
    stdout: &[u8],
    diagnostic: Option<&str>,
    eager: &str,
    hot: &str,
) {
    let vm = p.run(source);
    assert_eq!(vm.stdout, stdout, "{vm:?}");
    if let Some(suffix) = diagnostic {
        assert_eq!(vm.status.code(), Some(1), "{vm:?}");
        assert!(vm.stderr.ends_with(suffix.as_bytes()), "{vm:?}");
    } else {
        assert!(vm.status.success() && vm.stderr.is_empty(), "{vm:?}");
    }
    for (flag, stats) in [("--jit", eager), ("--jit-hot=2", hot)] {
        let out = isolated(p, &["run", "main.jx", flag, "--jit-stats"]);
        assert_eq!(out.status, vm.status, "{out:?}");
        assert_eq!(out.stdout, vm.stdout, "{out:?}");
        assert_eq!(
            out.stderr
                .strip_prefix(format!("jit: {stats}\n").as_bytes()),
            Some(vm.stderr.as_slice()),
            "{flag}: {out:?}"
        );
    }
}

#[test]
fn aliases_share_one_counter_but_same_named_definitions_stay_distinct() {
    let p = Project::new("jit-import-alias");
    p.write("left.jx", "export fn step(x:i32):i32 => x+1");
    p.write("right.jx", "export fn step(x:i32):i32 => x+10");
    // In hot mode the first run still enters all three step definitions.
    // Its second call compiles run. The local step stays cold thereafter.
    compare(
        &p,
        r#"
        import {step as left, step as same} from './left'
        import {step as right} from './right'
        fn step(x:i32):i32 => x+100
        fn run(x:i32):i32 => step(x)+left(x)*2+right(x)*3
        print(left(0),same(1),right(1))
        print(run(1),run(2),run(3))
    "#,
        b"1 2 11\n138 144 150\n",
        None,
        "compiled=4 calls=6",
        "compiled=3 calls=5 cold=4 declined=0 bytes=12288",
    );
}

#[test]
fn wide_parameters_and_results_cross_module_boundaries() {
    let p = Project::new("jit-import-wide");
    p.write(
        "dep.jx",
        "export fn sum(x:i64,y:i32):i64 => x+y\nexport fn flip(x:f64):f64 => -x",
    );
    compare(
        &p,
        r#"
        import {sum,flip} from './dep'
        fn wide(x:i64,y:i32):i64 => sum(x,y)+4294967296
        fn f(x:f64):f64 => 1/flip(x)
        print(wide(0,1),wide(4294967296,-1))
        print(f(0.0),f(-0.0))
    "#,
        b"4294967297 8589934591\n-Infinity Infinity\n",
        None,
        "compiled=4 calls=4",
        "compiled=2 calls=2 cold=4 declined=0 bytes=8192",
    );
}

#[test]
fn inlined_leaf_and_its_caller_report_their_own_overflow_sites() {
    let p = Project::new("jit-import-leaf");
    p.write("dep.jx", "export fn bump(x:i32):i32 => x+1");
    for (arg, diagnostic) in [
        (i32::MAX, "/dep.jx:1:31: i32 overflow\n"),
        (i32::MAX - 1, "main.jx:2:26: i32 overflow\n"),
    ] {
        compare(
            &p,
            &format!(
                "import {{bump}} from './dep'\nfn outer(x:i32):i32 => 10+bump(x)\nprint(outer(4))\nprint(outer({arg}))"
            ),
            b"15\n",
            Some(diagnostic),
            "compiled=2 calls=2",
            "compiled=1 calls=1 cold=2 declined=0 bytes=4096",
        );
    }
}

#[test]
fn transitive_tail_calls_keep_the_original_failure_module() {
    let p = Project::new("jit-import-tail");
    p.write("base.jx", "export fn rem(x:i32):i32 => 31%x");
    p.write(
        "middle.jx",
        "import {rem as step} from './base'\nexport fn relay(x:i32):i32 => step(x)",
    );
    compare(
        &p,
        r#"import {relay as next} from './middle'
fn outer(x:i32):i32 => next(x)
print(outer(7))
print(outer(0))"#,
        b"3\n",
        Some("/base.jx:1:31: remainder by zero\n"),
        "compiled=3 calls=2",
        "compiled=1 calls=1 cold=3 declined=0 bytes=4096",
    );
}

#[test]
fn a_shadowing_parameter_prevents_calling_the_import() {
    let p = Project::new("jit-import-shadow");
    p.write("dep.jx", "export fn step(n:i32):i32 => n+1");
    compare(
        &p,
        r#"import {step} from './dep'
fn blocked(step:i32):i32 => step(42)
print(step(1),step(2))
print(blocked(0))"#,
        b"2 3\n",
        Some("main.jx:2:29: 'step' is not callable\n"),
        "compiled=1 calls=2",
        "compiled=1 calls=1 cold=1 declined=0 bytes=4096",
    );
}

#[test]
fn effectful_import_keeps_its_caller_in_the_vm() {
    let p = Project::new("jit-import-effects");
    p.write(
        "dep.jx",
        "let total=0\nexport fn add(x:i32):i32 {total+=x;print(total);return total}",
    );
    compare(
        &p,
        r#"
        import {add as i32} from './dep'
        fn outer(x:i32):i32 => i32(x)+1
        fn safe(x:i32):i32 => x*2
        print(outer(1),outer(2),safe(3),safe(4))
    "#,
        b"1\n3\n2 4 6 8\n",
        None,
        "compiled=1 calls=2",
        "compiled=1 calls=1 cold=1 declined=0 bytes=4096",
    );
}
