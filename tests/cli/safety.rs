use super::*;

fn explain(p: &Project) -> String {
    success(p.jx(&["check", "main.jx", "--explain"]))
}
fn all_reject(p: &Project, msg: &str) {
    let mut previous = None;
    for args in [
        &["check", "main.jx"][..],
        &["run", "main.jx", "--check-safety"],
        &["build", "main.jx", "--check-safety", "-o", "app"],
    ] {
        let output = p.jx(args);
        assert!(output.stdout.is_empty());
        if let Some(prev) = previous {
            assert_eq!(output.stderr, prev);
        }
        previous = Some(output.stderr.clone());
        failure(output, msg);
        assert!(!p.0.join("app").exists());
    }
}

#[test]
fn check_never_runs_initializers_and_tracks_named_import_aliases() {
    let p = Project::new("check-imports");
    p.write("lib.jx","print('dependency'); export fn pick(first, second) => second\nexport fn store(box, value) {box.child=value;}");
    let source = "import {pick as choose,store as put} from './lib'\nprint('entry');\nconst a={}; const other={};\nconst alias=choose(second:a,first:other);\n";
    p.write("main.jx", source);
    let info = explain(&p);
    assert!(
        info.contains("'alias' refers to container at 3:9"),
        "{info}"
    );
    assert!(info.contains("2 modules"));
    assert!(!info.contains("dependency") && !info.contains("entry"));
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        "dependency\nentry\n"
    );
    p.write("main.jx", &format!("{source}put(alias,a);"));
    all_reject(
        &p,
        "main.jx:5:1: safety: property assignment would create a cycle",
    );
    p.write("lib.jx","print('never');\nconst a={};a.self=a;\nexport fn pick(first,second)=>second\nexport fn store(box,value){box.child=value;}");
    all_reject(&p, "lib.jx:2:14: safety:");
}

#[test]
fn checked_backends_reject_indirect_cycles_before_output_without_changing_default_execution() {
    let p = Project::new("check-mixed");
    let header = "struct Node { children: Node[] }\nconst leaf=Node {children:[]};\nconst root=Node {children:[leaf]};\nprint(root.children.length);\n";
    for (stmt, msg) in [
        ("leaf.children.push(root);", "5:15: safety: array push"),
        ("root.children[0]=root;", "5:1: safety: array assignment"),
        ("leaf.children=[root];", "5:6: safety: property assignment"),
    ] {
        p.write("main.jx", &format!("{header}{stmt}"));
        all_reject(&p, msg);
    }
    let legacy = p.both();
    assert_eq!(legacy.stdout, b"1\n");
    failure(legacy, "property assignment would create a cycle");
}

#[test]
fn last_reads_belong_to_lexical_bindings_not_to_their_storage() {
    let p = Project::new("check-slots");
    let good = "fn same(x){const ref=x;return ref;}\nconst a={};\nconst box={row:[same(a)]};\n{ const a={}; print(a); }\nconst {row}=box;\nconst [alias]=row;\nprint(alias);\n";
    p.write("main.jx", good);
    let info = explain(&p);
    for line in [
        "last direct read of 'a' in this body (binding at 2:7)",
        "last direct read of 'a' in this body (binding at 4:9)",
        "'alias' refers to container at 2:9",
        "return forwards value from 1:9",
    ] {
        assert!(info.contains(line), "{line}: {info}");
    }
    p.write("main.jx", &format!("{good}alias.next=box;"));
    all_reject(&p, "target at 2:9, stored value at 3:11");
}

#[test]
fn loops_and_merged_paths_do_not_publish_first_iteration_facts() {
    let p = Project::new("check-loop");
    let source = "let a={}; let b=a; let i=0;\nwhile i<2 {b={};i++;}\na.next=b; print(a==b);\n";
    p.write("main.jx", source);
    assert!(explain(&p).contains("runtime checks retained"));
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        "false\n"
    );
    p.write(
        "main.jx",
        "fn flag()=>true\nconst a={};let b={};if flag() {b=a;}else{b=a;} b.self=a;",
    );
    all_reject(&p, "property assignment would create a cycle");
    p.write(
        "main.jx",
        "let prev={};for i in 0..4 {const next={prev}; prev=next;} print(prev.prev==prev);",
    );
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        "false\n"
    );
}

#[test]
fn checked_build_and_run_preserve_methods_laziness_and_fresh_calls() {
    let p = Project::new("check-valid");
    p.write("main.jx","class Item(x:i32) { push(other:Item):i32=>other.x }\nfn pick(x:Item):Item=>x\nconst a=Item(42);const b=pick(a);\nconst yes=false; let data:i32[]=[]; if yes {data.push(1);}\nprint(b.push(a),a==b,Item(42)==a,data.length);");
    let expected = success(p.both());
    assert_eq!(expected, "42 true false 0\n");
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        expected
    );
    success(p.jx(&[
        "build",
        "main.jx",
        "--aot=strict",
        "--check-safety",
        "-o",
        "checked",
    ]));
    assert_eq!(
        success(
            Command::new(p.0.join("checked"))
                .env_clear()
                .output()
                .unwrap()
        ),
        expected
    );
    p.write("main.jx","const a:i32[]=[];const skip=true;if !skip {a.push(a);}\nprint(skip ? true : a.push(a)==0, false ? a.push(a) : 42);");
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        "true 42\n"
    );
}

#[test]
fn unknown_writes_and_call_effects_invalidate_old_edges_and_leave_dynamic_checks() {
    let p = Project::new("check-effects");
    for source in [
        "let x={};const a=[x];let i=0;a[i]={};x.a=a;print(a[0]==x);",
        "const x={};const box={x};fn change(o){o.x={};} change(box);x.a=box;print(box.x==x);",
        "const x={};const box={x};class Writer { change(){box.x={};} } Writer().change();x.a=box;print(box.x==x);",
        "const x={};const box={x};fn set(a,b){a.x=b;} set(box,{});x.a=box;print(box.x==x);",
        "let x={};const old=x;fn reset(){x={};}reset();old.a=x;print(old==x);",
    ] {
        p.write("main.jx", source);
        assert_eq!(
            success(p.jx(&["run", "main.jx", "--check-safety"])),
            "false\n"
        );
    }
    p.write("main.jx", "let i=0;const a=[{}];print(1);a[i].parent=a;");
    all_reject(&p, "property assignment would create a cycle");
    // Unlike a constant-valued slot, this index is opaque to the pass.
    // Only one of the two targets would create a cycle.
    p.write(
        "main.jx",
        "fn key()=>1-1\nconst x={};const a=[x,{}];print(1);a[key()].parent=x;",
    );
    assert!(explain(&p).contains("runtime checks retained"));
    let actual = p.jx(&["run", "main.jx", "--check-safety"]);
    assert_eq!(actual.stdout, b"1\n");
    failure(actual, "property assignment would create a cycle");
}

mod effects;

#[test]
fn check_is_read_only_requires_jx_and_reports_analysis_limits() {
    let p = Project::new("check-usage");
    p.write("main.jx", "print(missing());");
    assert!(success(p.jx(&["check", "--help"])).contains("--explain"));
    failure(p.jx(&["check", "main.js"]), "expected a .jx file");
    failure(p.jx(&["check", "main.jx", "--write"]), "usage: jx check");
    assert_eq!(
        fs::read_to_string(p.0.join("main.jx")).unwrap(),
        "print(missing());"
    );
    p.write("main.jx", "import { missing } from 'std.ascii'\nprint(99);");
    failure(p.jx(&["check", "main.jx"]), "does not export 'missing'");
    let big = "1;\n".repeat(8200);
    p.write("main.jx", &big);
    all_reject(&p, "safety analysis limit exceeded");
    assert!(success(p.jx(&["main.jx"])).is_empty());
    assert_eq!(fs::read_to_string(p.0.join("main.jx")).unwrap(), big);
}

#[test]
fn explain_compares_function_summaries_with_expansions() {
    let p = Project::new("check-summaries");
    p.write(
        "lib.jx",
        "export fn store(box, value) { box.child = value }\nexport fn mark(x, y) { x.v = 1; y.v = 2 }\n",
    );
    p.write(
        "main.jx",
        "import { store, mark } from './lib'\nconst a = {}; const b = {}\nstore(a, b)\nmark(a, a)\n",
    );
    let info = explain(&p);
    for line in [
        "main.jx:3:1: <module>: summary of 'store' agrees with expansion",
        "main.jx:4:1: <module>: summary of 'mark' does not apply: arguments may alias",
        "Summaries (observe only): 2 expanded calls compared; 1 agree, 0 less precise, 1 not applicable, 0 disagree",
        "General summaries (observe only): 2 expanded calls compared; 1 agree, 0 less precise, 1 not applicable, 0 disagree",
    ] {
        assert!(info.contains(line), "missing {line}\n{info}");
    }
    // Summaries only observe: the plain check and its summary line are unchanged.
    let plain = success(p.jx(&["check", "main.jx"]));
    assert!(!plain.contains("ummar"), "{plain}");
}

// A loop or recursion stops the expansion; the callee's summary still says
// what it can write, so facts it cannot touch survive and true cycles show.
#[test]
fn summaries_resolve_loops_and_recursion_without_false_cycles() {
    let p = Project::new("check-summary-apply");
    p.write(
        "main.jx",
        "fn fill(box, v) {\n  let i = 0\n  while i < 2 { i += 1 }\n  box.child = v\n}\nconst a = {}; const b = {}\nfill(a, b)\nb.back = a\n",
    );
    all_reject(
        &p,
        "main.jx:8:3: safety: property assignment would create a cycle",
    );
    let info = {
        p.write("main.jx", "fn fill(box, v) {\n  let i = 0\n  while i < 2 { i += 1 }\n  box.child = v\n}\nconst a = {}; const b = {}\nfill(a, b)\n");
        explain(&p)
    };
    assert!(
        info.contains("main.jx:7:1: <module>: call effects taken from the summary of 'fill'"),
        "{info}"
    );
    p.write(
        "main.jx",
        "fn walk(box, n: i32) {\n  if n > 0 { walk(box, n - 1) }\n  box.seen = true\n}\nconst c = {}; const d = {}\nc.x = d\nconst q = {}\nwalk(q, 3)\nd.y = c\n",
    );
    all_reject(
        &p,
        "main.jx:9:3: safety: property assignment would create a cycle",
    );
    // Mutual recursion: while g's summary is computed, f's is computed from
    // g's provisional one, which lacks g's own write to a.mark. That partial
    // summary of f must not be reused, or x.mark = y would survive f(x, 2)
    // and y.back = x would report a cycle that cannot happen.
    p.write(
        "main.jx",
        "fn f(a, n: i32) {\n  let i = 0\n  while i < 1 { i += 1 }\n  a.other = {}\n  if n > 0 { g(a, n - 1) }\n}\nfn g(a, n: i32) {\n  let i = 0\n  while i < 1 { i += 1 }\n  a.mark = {}\n  if n > 0 { f(a, n - 1) }\n}\nconst x = {}; const y = {}\nx.mark = y\nf(x, 2)\ny.back = x\nprint(x.mark == y)\n",
    );
    success(p.jx(&["check", "main.jx"]));
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        "false\n"
    );
    // The recursive call swaps its arguments, so the write to b.child only
    // shows on the second round. Stopping early would keep y.child = x.
    p.write(
        "main.jx",
        "fn swap(a, b, n: i32) {\n  let i = 0\n  while i < 1 { i += 1 }\n  a.child = {}\n  if n > 0 { swap(b, a, n - 1) }\n}\nconst x = {}; const y = {}\ny.child = x\nswap(x, y, 2)\nx.back = y\nprint(y.child == x)\n",
    );
    success(p.jx(&["check", "main.jx"]));
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        "false\n"
    );
}
