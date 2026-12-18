use super::*;

fn reject(p: &Project, source: &str, reason: &str) {
    p.write("main.jx", source);
    for args in [
        &["main.jx"][..],
        &["check", "main.jx"],
        &["run", "main.jx", "--check-safety"],
    ] {
        let out = p.jx(args);
        assert!(out.stdout.is_empty(), "{source}");
        failure(out, reason);
    }
    p.rejects_build(reason);
}

#[test]
fn adjacent_ranges_mutate_the_original_array_until_last_use() {
    let p = Project::new("span-exchange");
    let src = include_str!("../../examples/ranges.jx");
    let expected = "5 [3, 4, 1, 2, 5]\n";
    p.write("main.jx", src);
    assert_eq!(success(p.both()), expected);
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        expected
    );
    assert!(!success(p.jx(&["check", "main.jx", "--explain"])).contains("#loan"));
    let hints = success(p.jx(&["fmt", "main.jx", "--types"]));
    assert!(
        !hints.contains("#loan") && !hints.contains("unavailable"),
        "{hints}"
    );
    success(p.jx(&["fmt", "main.jx", "--write"]));
    assert!(success(p.jx(&["fmt", "main.jx"])).contains("no changes"));
    assert_eq!(success(p.both()), expected);
}

#[test]
fn fixed_ranges_allow_shared_reads_and_disjoint_single_elements() {
    let p = Project::new("span-fixed");
    p.write(
        "main.jx",
        r#"
fn inc(p){raw p[0]++;}
{
    const a:[i32;5]=[1,2,3,4,5]
    const alias=a
    const left=&a[0..3]
    const middle=&alias[1..4]
    const end=&a[4]
    const empty=&alias[2..2]
    inc(end)
    print(left.length,middle.length,empty.length,raw left[1],raw middle[0],raw end[0])
    const head=&a[0..2]
    const tail=&alias[2..5]
    raw head[1]+=raw tail[2]
    raw tail[0]++
    print(a)
}
"#,
    );
    assert_eq!(success(p.both()), "3 3 0 2 2 6\n[1, 8, 4, 4, 6]\n");
}

#[test]
fn known_partial_overlap_and_alias_resize_are_rejected_before_execution() {
    let p = Project::new("span-static");
    for action in [
        "const q=&b[0..2];print(raw q[0]);",
        "const q=&b[2..4];print(q.length);",
        "const q=&b[2];print(raw q[0]);",
        "b[2]++;",
        "print(a[1]);",
        "b.push(5);",
        "b.pop();",
    ] {
        reject(
            &p,
            &format!(
                "print(0);{{const a:i32[]=[1,2,3,4];const b=a;const p=&a[1..3];{action}raw p[0]++;}}"
            ),
            "borrow conflict",
        );
    }
    for code in [
        "const p=&a[2];const q=&a[1..3];raw q[0]++;print(raw p[0]);",
        "const p=&a[1..3];a[2]=5;print(p.length);",
        "const p=&a[0..1];for i in 0..2 {raw p[0]++;a[0]++;}",
        "const p=&a[0..1];a=[4];print(p.length);",
        "const p=&a[1..3];print(raw p[a.pop()]);",
    ] {
        reject(
            &p,
            &format!("{{let a:i32[]=[1,2,3];{code}}}"),
            "borrow conflict",
        );
    }
}

#[test]
fn dynamic_guards_compare_actual_storage_and_half_open_bounds() {
    let p = Project::new("span-dynamic");
    for (first, second) in [("0..k", "j..4"), ("1", "j..4"), ("0..k", "j")] {
        p.write(
            "main.jx",
            &format!(
                r#"
fn f(a:i32[],b:i32[],k:i32,j:i32):i32 {{
    const p=&a[{first}]
    const q=&b[{second}]
    raw p[0]+=raw q[0]
    return raw p[0]
}}
const a:i32[]=[1,1,1,1];const b:i32[]=[1,1,1,1]
print(f(a,b,2,1),f(a,a,2,2));print(f(a,a,2,1))
"#
            ),
        );
        success(p.jx(&["check", "main.jx"]));
        let out = p.backends();
        assert_eq!(out.stdout, b"2 3\n");
        failure(out, "borrow conflict");
    }
    p.write(
        "main.jx",
        r#"
fn gap(a:i32[],b:i32[],i:i32):i32 {
    const p=&a[0..a.length]
    const q=&b[i..i]
    raw p[0]+=q.length
    return raw p[0]
}
const a:i32[]=[7,8,9];print(gap(a,a,1),gap(a,a,3))
"#,
    );
    assert_eq!(success(p.backends()), "7 7\n");
}

#[test]
fn both_endpoints_and_relative_indices_are_evaluated_once_in_order() {
    let p = Project::new("span-order");
    p.write(
        "main.jx",
        r#"
let calls=0
fn mark(n:i32):i32 {calls++;print(n);return n;}
fn work(a:i32[],indices:i32[]):i32 {
    const p=&a[mark(1)..mark(3)]
    raw p[indices.pop()] += 7
    return raw p[indices.pop()]
}
const a:i32[]=[1,2,3,4];const indices:i32[]=[1,0]
print(work(a,indices),calls,indices.length,a)
{let lo=0;let hi=2;const p=&a[lo..hi];lo=2;hi=3;print(p.length,raw p[1]);}
{const p=&a[0..1];const q=&a[raw p[0]..3];raw q[0]++;print(a);}
"#,
    );
    assert_eq!(
        success(p.both()),
        "1\n3\n3 2 0 [1, 9, 3, 4]\n2 9\n[1, 10, 3, 4]\n"
    );
}

#[test]
fn admission_and_relative_bounds_fail_at_separate_lazy_locations() {
    let p = Project::new("span-bounds");
    for bounds in ["-1..1", "2..1", "0..4", "4..4"] {
        p.write(
            "main.jx",
            &format!("{{const a:i32[]=[1,2,3];const p=&a[{bounds}];print(42);}}"),
        );
        let out = p.backends();
        assert!(out.stdout.is_empty());
        failure(out, "borrow range out of bounds");
    }
    for access in ["print(raw p[-1]);", "raw p[1]=8;", "raw p[2147483647]++;"] {
        p.write("main.jx",&format!("{{const a:i32[]=[1,2,3];const p=&a[1..2];print(false ? raw p[1] : raw p[0]);{access}}}"));
        let out = p.backends();
        assert_eq!(out.stdout, b"2\n");
        failure(out, "borrow range index out of bounds");
    }
    p.write(
        "main.jx",
        "{const a:i32[]=[];const p=&a[0..0];print(p.length);print(raw p[0]);}",
    );
    let out = p.backends();
    assert_eq!(out.stdout, b"0\n");
    failure(out, "borrow range index out of bounds");
    for code in [
        "const p=&a[0.0..1];",
        "const p=&a[0..true];",
        "const p=&a[0..1];print(raw p[0.0]);",
    ] {
        failure(
            p.run(&format!("{{const a:i32[]=[3];{code}}}")),
            "loan index must be i32",
        );
    }
}

#[test]
fn projected_ranges_preserve_callers_aliases_casts_and_argument_order() {
    let p = Project::new("span-import");
    p.write(
        "ops.jx",
        r#"
export fn window(a:i32[],lo:i32,hi:i32)=>&a[lo..hi]
export fn head(a)=>&a[0..2]
export fn rest(a,n)=>&a[2..n]
export fn inc(p){raw p[0]++;}
"#,
    );
    let header = "import {window as part,head,rest,inc} from './ops'\n";
    p.write(
        "main.jx",
        &format!(
            "{header}{}",
            r#"
fn mark(i:i32):i32 {print(i);return i;}
{
    const a:i32[]=[1,2,3,4]
    const p=part(a,mark(1),mark(3))
    inc(p)
    raw p[1]+=raw p[0]
    const x=head(a)
    const y=rest(a,4)
    print(raw x[1],raw y[0],a)
}
"#
        ),
    );
    assert_eq!(success(p.both()), "1\n3\n3 6 [1, 3, 6, 4]\n");
    let out=p.run(&format!("{header}fn hi():i32 {{print(7);return 2;}}\n{{const a:i32[]=[1,2];const p=part(a,0.5,hi());}}"));
    assert_eq!(out.stdout, b"7\n");
    failure(out, "expected an in-range i32 integer");
    reject(
        &p,
        &format!("{header}{{const a:i32[]=[1,2];const p=part(a,0,2);a[1]++;inc(p);}}"),
        "borrow conflict",
    );
}

#[test]
fn stable_splits_and_loop_indices_work_across_projections() {
    let p = Project::new("span-opt-split");
    p.write(
        "part.jx",
        "export fn part(a:i32[],lo:i32,hi:i32)=>&a[lo..hi]",
    );
    p.write(
        "main.jx",
        r#"
import {part} from './part'
fn rotate(a:i32[],cut:i32) {
    const x=part(a,cut-2,cut)
    const y=part(a,cut,cut+2)
    for i in 0..x.length {
        const next=(i+1)%x.length
        raw y[i]=raw x[next]
    }
    a[cut]++
    raw x[1]++
    return 0
}
fn bump(a:i32[],end:i32) {
    const p=&a[1..end]
    for i in 0..p.length {
        if i==1 {continue;}
        raw p[i]++
    }
    return 0
}
const a:i32[]=[0,10,20,30,40,0]
rotate(a,3)
bump(a,5)
bump(a,1)
print(a)
{const b:[i32;3]=[1,2,3];const p=&b[0..3];for i in 0..p.length {raw p[i]+=1;}print(b);}
"#,
    );
    let expected = "[0, 11, 21, 22, 11, 0]\n[2, 3, 4]\n";
    assert_eq!(success(p.both()), expected);
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        expected
    );
}

#[test]
fn mutable_or_shadowed_split_still_checks_actual_overlap() {
    let p = Project::new("span-opt-overlap");
    for change in [
        "n--;",
        "const v=&n;raw v[0]--;",
        "dec(&n);",
        "const n:i32=1;",
    ] {
        p.write(
            "main.jx",
            &format!(
                r#"
fn dec(p){{raw p[0]--;}}
fn f(a:i32[],n:i32) {{
    const p=&a[0..n]
    {{ {change} const q=&a[n..4]; raw p[0]+=raw q[0]; }}
    return 0
}}
const a:i32[]=[1,2,3,4];f(a,2);print(a)
"#
            ),
        );
        let out = p.both();
        assert!(out.stdout.is_empty());
        failure(out, "borrow conflict");
    }
    p.write("main.jx", "let cut:i32=2;fn change():i32 {cut++;return 4;} {const a:i32[]=[1,2,3,4];const p=&a[cut..change()];const q=&a[0..cut];raw p[0]+=raw q[0];}");
    failure(p.both(), "borrow conflict");
}

#[test]
fn loop_proofs_do_not_follow_reassignment_shadowing_or_another_span() {
    let p = Project::new("span-opt-counter");
    for code in [
        "for i in 0..p.length {i=2;raw p[i]++;}",
        "for i in 0..p.length {inc(&i);raw p[i]++;}",
        "for i in 0..p.length {let j=(i+1)%p.length;j++;raw p[j]++;}",
        "for i in 0..p.length {{const i=2;raw p[i]++;}}",
        "for i in 0..p.length {for i in 2..3 {raw p[i]++;}}",
        "for i in -1..p.length {raw p[i]++;}",
        "for i in 0..p.length {raw p[(i-1)%p.length]++;}",
        "for i in 0..4 {raw p[i%-4]++;}",
        "const q=&b[0..n];for i in 0..q.length {raw p[i]++;}",
        "for i in 0..p.length {{const p=&b[0..1];raw p[i]++;}}",
    ] {
        p.write(
            "main.jx",
            &format!(
                r#"
fn inc(v){{raw v[0]++;}}
fn f(a:i32[],b:i32[],n:i32) {{const p=&a[1..n];{code}return 0;}}
const a:i32[]=[1,2,3,4];const b:i32[]=[0,1,2,3];f(a,b,3);print(a)
"#
            ),
        );
        let out = p.both();
        assert!(out.stdout.is_empty(), "{code}");
        failure(out, "borrow range index out of bounds");
    }
}

#[test]
fn optimized_offsets_keep_admission_and_arithmetic_failures() {
    let p = Project::new("span-opt-errors");
    for (body, reason) in [
        (
            "const p=&a[2..5];print(p.length);",
            "borrow range out of bounds",
        ),
        (
            "const p=&a[3..2];print(p.length);",
            "borrow range out of bounds",
        ),
        ("const p=&a[n..n+4];print(p.length);", "i32 overflow"),
        (
            "const p=&a[1..3];for i in 1..p.length {raw p[(i+2147483647)%p.length]++;}",
            "i32 overflow",
        ),
        (
            "const p=&a[0..0];for i in 0..1 {raw p[i%p.length]++;}",
            "remainder by zero",
        ),
        (
            "const p=&a[2..2];raw p[0]++;",
            "borrow range index out of bounds",
        ),
    ] {
        p.write(
            "main.jx",
            &format!("fn f(a:[i32;4],n:i32){{{body} return 0;}} const a:[i32;4]=[1,2,3,4]; f(a,2147483647);"),
        );
        let out = p.both();
        assert!(out.stdout.is_empty());
        failure(out, reason);
    }
}

#[test]
fn ranges_cannot_escape_rebind_or_bypass_ordinary_alias_guards() {
    let p = Project::new("span-escapes");
    for (code, why) in [
        (
            "fn f(a:i32[]){const p=&a[0..1];return p;}",
            "cannot be rebound",
        ),
        ("fn bad(a,lo,hi)=>&a[hi..lo]", "cannot escape"),
        ("fn bad(a,i)=>&a[i..i]", "cannot escape"),
        (
            "{const a:i32[]=[1];const p=&a[0..1];const q=&p[0..1];}",
            "cannot itself be a borrow",
        ),
        (
            "{const a:i32[]=[1];const p=&a[0..p.length];}",
            "own initializer",
        ),
        (
            "{const a:i32[]=[1];const p=&a[0..1];print(raw p[f()]);}",
            "cannot prove call effects",
        ),
        (
            "{const a:i32[]=[1];const p=&a[0];print(raw p[1]);}",
            "only permits raw access at [0]",
        ),
        (
            "{const a:i32[]=[1];print(a[0..1]);}",
            "expected property name",
        ),
    ] {
        reject(&p, code, why);
    }
    for stmt in ["b[i]++;", "print(b[i]);", "b.pop();", "b.push(4);"] {
        p.write("main.jx",&format!("fn go(a:i32[],b:i32[],i:i32):i32{{const p=&a[1..3];{stmt}raw p[0]++;return a[1];}} const a:i32[]=[1,2,3];const b:i32[]=[1,2,3];print(go(a,b,1));print(go(a,a,1));"));
        let out = p.both();
        assert!(out.stdout.ends_with(b"3\n"));
        failure(out, "borrow conflict");
    }
}
