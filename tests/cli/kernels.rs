use super::*;

const HEADER: &str = "import {slot,submit,startMap,join,resultBuffer,requestStop,joinFor,setDeadline} from 'std.task'\nimport {buffer,borrowRead,borrowWrite,read,write,release,close} from 'std.resource'\n";
const INVALID: &str = "startMap requires a named, closed fn(i32): i32";
fn checked(name: &str, source: &str) -> Output {
    let p = Project::new(name);
    p.write("main.jx", &format!("{HEADER}{source}"));
    let out = p.backends();
    let extra = p.jx(&["run", "main.jx", "--check-safety"]);
    assert_eq!(out.status, extra.status, "{source}");
    assert_eq!(out.stdout, extra.stdout, "{source}");
    assert_eq!(out.stderr, extra.stderr, "{source}");
    out
}
fn reject(p: &Project, source: &str) {
    let text = format!(
        "{HEADER}print('never');\n{source}\nconst q=slot();submit(q,buffer(1));parallel {{startMap(q,f)}}"
    );
    let out = p.run(&text);
    assert_eq!(out.stdout, b"", "{text}");
    failure(out, INVALID);
    failure(p.jx(&["check", "main.jx"]), INVALID);
    p.rejects_build(INVALID);
}

#[test]
fn example_combines_constants_early_returns_and_a_forward_call() {
    let p = Project::new("kernel-example");
    p.write("main.jx", include_str!("../../examples/kernels.jx"));
    assert_eq!(success(p.both()), "0 17 100\n");
    success(p.jx(&["check", "main.jx", "--explain"]));
    assert!(!success(p.jx(&["fmt", "main.jx", "--types"])).contains("unavailable"));
    success(p.jx(&["fmt", "main.jx", "--write"]));
    assert_eq!(success(p.backends()), "0 17 100\n");
}

#[test]
fn nested_scopes_and_helper_returns_match_ordinary_calls() {
    let out = checked(
        "kernel-scopes",
        r#"
fn fn1(x:i32):i32 {if x==0 {return 19} return 100%x}
fn f(x:i32):i32 {
 const k0=x+1; const neg:bool=x<0;
 if neg {const k0:i32=-x; if k0<7 {return fn1(k0)+1} else {return k0-2}}
 {const x=fn1(k0); if x>10 {return x*2}}
 return fn1(x)
}
const q=slot();const b=buffer(513);const w=borrowWrite(b);
for i in 0..513 {write(w,i,i-256)}release(w);submit(q,b);
parallel all {const result=resultBuffer(startMap(q,f));defer close(result);const r=borrowRead(result);
 for i in 0..513 {if read(r,i)!=f(i-256) {print("wrong",i)}}
 print(read(r,0),read(r,256),read(r,512));}
"#,
    );
    assert_eq!(success(out), "254 19 200\n");
}

#[test]
fn lazy_branches_skip_unselected_failing_initializers_and_calls() {
    let out = checked(
        "kernel-lazy",
        r#"
fn fault(x:i32):i32 {const fail=1%x; return 7}
fn f(x:i32):i32 {
 const safe = x==0 ? true : false;
 if safe {return safe ? 11 : fault(x)}
 if x<0 {const y=2147483647-x;return y}
 return fault(x)
}
const q=slot();submit(q,buffer(2));parallel {const w=startMap(q,f);print(read(borrowRead(resultBuffer(w)),0),f(0))}
"#,
    );
    assert_eq!(success(out), "11 11\n");
}

#[test]
fn unused_initializers_and_ignored_arguments_still_fail_in_source_order() {
    let out = checked(
        "kernel-eager",
        r#"
fn ignore(x:i32):i32=>7
fn first(x:i32):i32{const unused=1%x;const later=2147483647+(1+x);return 3}
fn second(x:i32):i32=>ignore(2147483647+(x+1))
fn third(x:i32):i32 {const min=(-2147483647-1)+x;return min%(-1)}
fn fourth(x:i32):i32=>ignore(1%x)+second(x)
const q=slot();parallel all {
 submit(q,buffer(1));startMap(q,first);
 submit(q,buffer(1));startMap(q,second);
 submit(q,buffer(1));startMap(q,third);
 submit(q,buffer(1));startMap(q,fourth);
 submit(q,buffer(0));print(join(startMap(q,first)));
}
"#,
    );
    assert_eq!(out.stdout, b"completed\n");
    failure(
        out,
        "parallel all: #1: worker remainder by zero; #2: worker i32 overflow; #3: worker i32 overflow; #4: worker remainder by zero",
    );
}

#[test]
fn private_helpers_and_import_aliases_keep_declaration_module_identity() {
    let p = Project::new("kernel-import");
    p.write("a.jx","print('a');export fn adjust(x:i32):i32 {const y=hidden(x);return y+1}\nfn hidden(x:i32):i32=>x*3");
    p.write("b.jx","import {adjust as scale} from './a'\nprint('b');export fn adjust(x:i32):i32=>scale(hidden(x))\nfn hidden(x:i32):i32=>x+5");
    p.write("main.jx",&format!("{HEADER}{}",r#"import {adjust as left} from './a'
import {adjust as right} from './b'
fn hidden(x:i32):i32=>x-50
fn f(x:i32):i32{const y=right(x);return left(y)}
const q=slot();submit(q,buffer(1));parallel {const b=resultBuffer(startMap(q,f));print(read(borrowRead(b),0),f(0),hidden(0))}
"#));
    assert_eq!(success(p.backends()), "a\nb\n49 49 -50\n");
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        "a\nb\n49 49 -50\n"
    );
}

#[test]
fn tdz_and_shadowed_callees_cannot_fall_back_to_outer_bindings() {
    let p = Project::new("kernel-tdz");
    for entry in [
        "fn f(g:i32):i32=>g(0)",
        "fn f(x:i32):i32{const g=3;return g(x)}",
        "fn f(x:i32):i32{const y=g(x);const g=2;return y}",
        "fn f(x:i32):i32{if x>0 {const x=x+1;return x}return x}",
        "fn f(x:i32):i32{const y=3;{const t=y;const y=x;return t}}",
        "fn f(x:i32):i32{if x==0 {const y=x}return y}",
    ] {
        reject(&p, &format!("fn g(x:i32):i32=>x+1\n{entry}"));
    }
}

#[test]
fn rejects_transitive_effects_recursion_and_unchecked_binding_types() {
    let p = Project::new("kernel-reject");
    for body in [
        "fn g(x:i32):i32{print(x);return x}",
        "const k=7;fn g(x:i32):i32=>x+k",
        "fn g(x:i32):i32=>f(x)",
        "fn g(x:i32):i32{const a=join(x);return x}",
        "fn g(x:i32):i32{if false {return g(x)}return 0}",
        "fn g(x:i32):i32{let t=x;return t}",
        "fn g(x:i32):i32{const t:bool=x;return 1}",
        "fn g(x:i32):i32{const t:i32=x<0;return t}",
        "fn g(x:i32):i32{const t=x<0?false:1;return x}",
        "fn g(x:i32):i32{if x{return 1}return 0}",
        "fn g(x:i32):i32{while false {print(1)}return x}",
        "fn g(x:i32):i32{defer print(x);return 1}",
        "fn g(x:i32):i32{const [a]=[x];return a}",
        "fn g(x:i32):i32{const y=x;return y;print(x)}",
        "fn g(x:i32=2):i32=>x",
    ] {
        reject(
            &p,
            &format!("{body}\nfn f(x:i32):i32{{if x==0 {{return 0}}return g(x)}}"),
        );
    }
    for call in ["g(x:x)", "g(x,x)", "g()", "g(x<0)"] {
        reject(&p, &format!("fn g(x:i32):i32=>x\nfn f(x:i32):i32=>{call}"));
    }
}

#[test]
fn expanded_cost_charges_each_call_and_both_branches() {
    let p = Project::new("kernel-cost");
    // 29 nodes in g, two calls with one argument each, plus the conditional
    // and a one-node boolean test: 1 + 1 + 2*(1+1+29) == 64.
    let helper = format!("fn g(x:i32):i32=>x{}\n", "+1".repeat(14));
    let out = checked(
        "kernel-exact",
        &format!(
            "{helper}fn f(x:i32):i32=>true?g(x):g(x)\nconst q=slot();submit(q,buffer(1));parallel {{print(read(borrowRead(resultBuffer(startMap(q,f))),0))}}"
        ),
    );
    assert_eq!(success(out), "14\n");
    reject(&p, &format!("{helper}fn f(x:i32):i32=>x==0?g(x):g(x)"));
    reject(
        &p,
        "fn a(x:i32):i32=>x+1\nfn b(x:i32):i32=>a(x)+a(x)\nfn c(x:i32):i32=>b(x)+b(x)\nfn d(x:i32):i32=>c(x)+c(x)\nfn f(x:i32):i32=>d(x)+d(x)",
    );
}

#[test]
fn depth_bound_is_independent_of_source_order_and_module_boundaries() {
    let p = Project::new("kernel-depth");
    let mut chain = String::new();
    for i in 0..7 {
        chain += &format!("fn f{i}(x:i32):i32=>f{}(x)\n", i + 1);
    }
    chain += "fn f7(x:i32):i32=>x+9\n";
    p.write("ops.jx", &format!("export {chain}"));
    p.write("main.jx",&format!("{HEADER}import {{f0}} from './ops'\nconst q=slot();submit(q,buffer(1));parallel {{print(read(borrowRead(resultBuffer(startMap(q,f0))),0))}}"));
    assert_eq!(success(p.backends()), "9\n");
    reject(&p, "import {f0} from './ops'\nfn f(x:i32):i32=>f0(x)");
    reject(&p, &format!("fn f(x:i32):i32=>f0(x)\n{chain}"));
    reject(
        &p,
        &format!(
            "{}\nfn f(x:i32):i32=>f0(x)",
            chain.lines().rev().collect::<Vec<_>>().join("\n")
        ),
    );
}

#[test]
fn composed_kernel_keeps_eager_defer_arguments_and_group_cleanup() {
    let out = checked(
        "kernel-defer",
        r#"
fn adjust(x:i32):i32{const z=x+1;if z>0{return z}return 0}
fn transform(x:i32):i32{const v=adjust(x);return v+2147483647}
fn pick(q){print("pick");return q}
const q=slot();submit(q,buffer(1));errdefer print("outside");
parallel {defer startMap(pick(q),transform);print("inside")}
"#,
    );
    assert_eq!(out.stdout, b"pick\ninside\noutside\n");
    failure(out, "parallel: #1: worker i32 overflow");
}

#[test]
fn timed_wait_and_stop_never_publish_partial_composed_results() {
    let out = checked(
        "kernel-control",
        r#"
fn twice(n:i32):i32 {const y=n*2;return y}
fn apply(x:i32):i32{const n=twice(x+2);if n>100{return 100}return twice(n)}
const q=slot();parallel {setDeadline(60000);
 for i in 0..20 {
    const b=buffer(1048576);write(borrowWrite(b),1048575,i);submit(q,b);
    const w=startMap(q,apply);const seen=joinFor(w,0);
    const stop=requestStop(w);
    if stop {if join(w)!="cancelled" {print("lost")}}
    else {const out=resultBuffer(w);defer close(out);if read(borrowRead(out),1048575)!=apply(i) {print("partial")}}
 }
 print("ok")
}
"#,
    );
    assert_eq!(success(out), "ok\n");
}
