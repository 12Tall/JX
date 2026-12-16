use super::*;

fn checked(p: &Project, source: &str, expected: &str) {
    p.write("main.jx", source);
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        expected
    );
    assert_eq!(success(p.jx(&["main.jx"])), expected);
}

#[test]
fn live_module_cells_follow_rebinding_and_isolate_same_named_globals() {
    let p = Project::new("effects-live");
    p.write("store.jx","export let active={};\nexport fn install(next){active=next;}\nexport fn current()=>active\n");
    p.write("relay.jx","import {active as item,install as save} from './store'\nexport fn replace(x){ const old=item;save(x);return old; }\nexport fn write(v){item.value=v;}");
    let src = "import {replace,write} from './relay'\nimport {active as live,current} from './store'\nconst active={};const old=replace(active);old.next=current();print(old==live,live==active);\n";
    checked(&p, src, "false true\n");
    let info = explain(&p);
    assert!(
        info.contains("store.jx:1:") && info.contains("callee frame"),
        "{info}"
    );
    p.write("main.jx", &format!("{src}write(old);"));
    all_reject(&p, "main.jx:4:1: safety: property assignment");
    failure(p.jx(&["check", "main.jx"]), "relay.jx:3:");
    failure(p.jx(&["main.jx"]), "would create a cycle");
}

#[test]
fn nested_return_and_mutation_share_storage_but_factory_calls_do_not() {
    let p = Project::new("effects-chain");
    let src = "fn factory(x){const fresh={rows:[{x}]}; return fresh;}\nfn get(box)=>inner(box.rows)\nfn inner([row])=>row.x\nfn set(box,next){const before=get(box);box.rows[0].x=next;return before;}\nconst a={};const b={};const left=factory(a);const right=factory(a);const old=set(left,b);\nold.owner=left;print(get(right)==a,get(left)==b,left==right);\n";
    checked(&p, src, "true true false\n");
    for edge in [
        "get(right).edge=right;",
        "b.edge=left;",
        "get(left).edge=b;",
    ] {
        p.write("main.jx", &format!("{src}{edge}"));
        all_reject(&p, "property assignment would create a cycle");
    }
}

#[test]
fn interface_calls_use_exact_receivers_and_super_uses_lexical_owners() {
    let p = Project::new("effects-interface");
    p.write("types.jx", "export struct Node { children: Node[] }\nexport interface Root { get(): Node }\nexport class First(a:Node):Root { get():Node=>a }\nexport fn peek(x:Root):Node=>x.get()\n");
    let src = "import {Node,First as Base,peek} from './types'\nclass Second(b:Node):Base { override get():Node=>b\noriginal():Node=>super.get() }\nconst a=Node {children:[]};const b=Node {children:[]};const x=Second(a,b);\n";
    checked(
        &p,
        &format!("{src}peek(x).children.push(a);print(x.original()==a,peek(x)==b);"),
        "true true\n",
    );
    success(p.jx(&["build", "main.jx", "--check-safety", "-o", "typed"]));
    assert_eq!(
        success(Command::new(p.0.join("typed")).output().unwrap()),
        "true true\n"
    );
    for call in [
        "peek(x).children.push(b);",
        "x.original().children.push(a);",
    ] {
        p.write("main.jx", &format!("{src}{call}"));
        all_reject(&p, "safety: array push");
        failure(p.jx(&["main.jx"]), "array push would create a cycle");
    }
}

#[test]
fn forwarding_walks_private_components_and_preserves_return_this() {
    let p = Project::new("effects-forward");
    p.write("parts.jx","class Core(data){get()=>data\n change(v){data=v;return this}}\nexport class Kit(value,...Core(value) as part)\n");
    let src = "import {Kit as Module} from './parts'\nclass Pack(seed,...Module(seed) as part)\nclass Special:Pack\nconst old={};const next={};const pack=Special(old);const component=pack.change(next);\n";
    checked(
        &p,
        &format!("{src}old.link=next;print(component==pack,pack.get()==next);"),
        "false true\n",
    );
    for call in [
        "component.get().edge=next;",
        "pack.get().edge=pack;",
        "component.change(component);",
    ] {
        p.write("main.jx", &format!("{src}{call}"));
        all_reject(&p, "property assignment would create a cycle");
        failure(p.jx(&["main.jx"]), "would create a cycle");
    }
}

#[test]
fn dynamic_reads_require_all_candidates_and_writes_forget_old_edges() {
    let p = Project::new("effects-index");
    let src = "fn key()=>0+1\nconst a={};const b={};const items=[a,b];\n";
    for edge in [
        "items[key()].parent=items;",
        "for item in items {item.parent=items;}",
        "let i=1;items[i].parent=b;",
        "fn choose(x,i)=>x[i]\nchoose(items,1).parent=b;",
        "const selected=items[key()];selected.self=selected;",
    ] {
        p.write("main.jx", &format!("{src}{edge}"));
        all_reject(&p, "property assignment would create a cycle");
        failure(p.jx(&["main.jx"]), "would create a cycle");
    }
    for good in [
        "items[key()].parent=a;",
        "b.child=a;items[key()].child={};a.link=b;",
        "const prior=items[key()];items[1]={};prior.parent=items;",
        "fn zero()=>1-1\nitems[key()].parent=items[zero()];",
        "for item in items {items[0]={};items[1]={};item.parent=items;break;}",
    ] {
        checked(&p, &format!("{src}{good}print(1);"), "1\n");
    }
}

#[test]
fn large_scalar_tables_keep_high_reference_edges_and_forget_replaced_values() {
    let p = Project::new("effects-table");
    let writes = (0..90)
        .map(|i| format!("table[{i}]={i};\n"))
        .collect::<String>();
    for value in ["0,", "-1,"] {
        let source = format!(
            "const table=[{}];\n{writes}print(table[89]);",
            value.repeat(4096).trim_end_matches(',')
        );
        checked(&p, &source, "89\n");
    }
    let src = format!("const item={{}};const table=[{}item];", "0,".repeat(4095));
    p.write("main.jx", &format!("{src}item.back=table;"));
    all_reject(&p, "property assignment would create a cycle");
    checked(
        &p,
        &format!("{src}table[4095]=1;item.back=table;print(table[4095]);"),
        "1\n",
    );
}

#[test]
fn conditional_effects_respect_identity_guards_and_rejoin_after_branches() {
    let p = Project::new("effects-guards");
    for src in [
        "const a={};const b={row:[a]};if b.row[0]!=a {a.parent=b;}",
        "class List(children:List[])\nconst a=List([]);const b=a;if a!=b {a.children.push(b);}",
        "fn configure(x,enabled=false){if enabled {x.self=x;}} configure({});",
        "fn skip()=>false\nconst a={};const flag={v:skip()};if flag.v {a.self=a;}",
        "const a={};for i in 0..0 {a.self=a;}for e in [] {a.self=a;}",
        "const a={};switch (1) {case 2:a.self=a;break;default:break;}",
        "fn make(x={})=>x\nconst a=make();a.other=make();",
        "fn choose(a,b,flag){if flag {return 0;}a.ref=b;return 1;}const a={};choose(a,a,1+1==2);",
    ] {
        checked(&p, &format!("{src}\nprint(7);"), "7\n");
    }
    for src in [
        "fn configure(x,enabled=false){if enabled {x.self=x;}} configure({},true);",
        "fn set(a,b,c){if c {print(1);}a.next=b;}const x={};set(x,x,1+1==2);",
        "fn make(x={})=>x\nconst a=make();a.self=a;",
        "const root={};fn pick(x=root){const root={};return x;}pick().self=root;",
        "fn once(a,b){for i in 0..1 {a.next=b;}}const x={};once(x,x);",
        "const x={};for item in [x] {item.self=x;}",
    ] {
        p.write("main.jx", src);
        all_reject(&p, "safety: property assignment");
        failure(p.jx(&["main.jx"]), "would create a cycle");
    }
}

#[test]
fn explanations_distinguish_scalar_results_and_actual_reads_from_retained_references() {
    let p = Project::new("effects-explain");
    p.write("main.jx","fn asInt(x):i32=>x\nfn inc(n){const v=asInt(n);return v+1;}\nconst a={};const flag=false;\nprint(a);\nprint(flag?a:1,inc(2.0));\nlet saved={};fn save(x){saved=x;}save(a);\nfn put(o,v){o.next=v;}put({},a);");
    let info = explain(&p);
    assert!(
        !info.contains("'asInt' returns reference") && !info.contains("'v' refers to"),
        "{info}"
    );
    assert!(
        !info
            .lines()
            .any(|l| l.contains("main.jx:5:") && l.contains("last direct read of 'a'")),
        "{info}"
    );
    p.write(
        "main.jx",
        "const a={};const flag=false;\nprint(a);\nprint(flag?a:1);\nif flag { print(a); }",
    );
    let lazy = explain(&p);
    let reads: Vec<_> = lazy
        .lines()
        .filter(|l| l.contains("last direct read of 'a'"))
        .collect();
    assert!(
        reads.len() == 1 && reads[0].contains("main.jx:2:"),
        "{lazy}"
    );
    assert!(
        info.contains("stored in module binding 'saved'")
            && info.contains("stored through parameter"),
        "{info}"
    );
}

#[test]
fn capture_operands_before_rebinding_and_keep_fallback_calls_conservative() {
    let p = Project::new("effects-order");
    let src = "let i=0;const a={};const b={};const x=[a,b];\nfn change(){i=1;return b;}\nfn pick(a,b=a)=>b\nfn put(flag,o,v){if flag {o.item=v;}}\n";
    checked(
        &p,
        &format!("{src}x[i]=change();a.parent=x;put(false,a,a);print(i,x[0]==b);"),
        "1 true\n",
    );
    for edge in [
        "x[i]=change();x[0].item=b;",
        "put(true,a,a);",
        "pick(a).item=a;",
        "pick(b:a,a:b).item=a;",
    ] {
        p.write("main.jx", &format!("{src}{edge}"));
        all_reject(&p, "property assignment would create a cycle");
    }
    for good in [
        "fn f(n){if n==0 {x[0]={};return 1;}return f(n-1);}\nf(2);",
        "fn reset(){x[0]={};return 0;}\nfn opaque(n=reset())=>n\nopaque();",
        "fn clear(){for j in 0..2 {x[j]={};}} clear();",
    ] {
        checked(
            &p,
            &format!("{src}{good}a.parent=x;print(x[0]==a);"),
            "false\n",
        );
    }
}
