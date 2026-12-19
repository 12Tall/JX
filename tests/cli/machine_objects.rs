//! Dynamic object contracts for the VM and independent Linux x64 ELF.
use super::*;

fn compare(name: &str, source: &str, stdout: &str, error: Option<&str>) {
    let p = Project::new(name);
    p.write("main.jx", source);
    let vm = isolated(&p, &["run", "main.jx"]);
    assert_eq!(vm.stdout, stdout.as_bytes(), "{vm:?}");
    if let Some(diagnostic) = error {
        assert_eq!(vm.status.code(), Some(1));
        assert_eq!(vm.stderr, format!("main.jx:{diagnostic}\n").as_bytes());
    } else {
        assert!(vm.status.success() && vm.stderr.is_empty(), "{vm:?}");
    }
    success(compile(&p));
    fs::remove_file(p.0.join("main.jx")).unwrap();
    let app = p.app();
    assert_eq!(app.status, vm.status, "{app:?}");
    assert_eq!(app.stdout, vm.stdout, "{app:?}");
    assert_eq!(app.stderr, vm.stderr, "{app:?}");
}

#[test]
fn json_has_observes_keys_including_null_without_inserting_missing_fields() {
    compare(
        "jx-has",
        r#"
import {has as exists} from "std.json"
let calls=0
const data={a:null,中文:1}
fn target(){ calls++; return data }
fn key():string { calls+=10; data.added=null; return "added" }
const holder={item:data,key:"中"+"文"}
print(JSON.has({},""), JSON.has(data,"a"), exists(data,"b"), data.b, data)
print(JSON.has(holder.item,holder.key), exists(data,"中"), JSON.has(data,"文中"))
print(JSON.has(target(),key()),calls,exists(data,"added"),data)
class Box(a:i32,b:string)
const b=Box(1,"x")
const wrap={inner:b}
print(JSON.has(b,"a"),JSON.has(wrap.inner,"b"),JSON.has(b,"c"))
class User { has(a:i32,b:i32):i32 => a+b }
fn shadow(JSON:User):i32 => JSON.has(2,3)
print(shadow(User()))
"#,
        concat!(
            "false true false null {a: null, 中文: 1}\n",
            "true false false\n",
            "true 11 true {a: null, 中文: 1, added: null}\n",
            "true true false\n5\n"
        ),
        None,
    );
}

#[test]
fn json_has_checks_dynamic_operands_and_parsed_objects() {
    for (name, source) in [
        (
            "jx-has-key",
            "const obj={key:1}\nprint(JSON.has({},obj.key))",
        ),
        (
            "jx-has-base",
            "const obj={a:1}\nprint(JSON.has(obj.a,\"x\"))",
        ),
    ] {
        compare(
            name,
            source,
            "",
            Some("2:12: JSON.has expects an object and a string key"),
        );
    }

    for source in [
        r#"import {parse} from "std.json"; print(parse("{}"))"#,
        r#"print(JSON.parse("{}"))"#,
    ] {
        compare("jx-has-codec", source, "{}\n", None);
    }
}

#[test]
fn default_elf_encodes_arguments_after_removing_the_source() {
    let p = Project::new("jx-json-args");
    p.write("main.jx", include_str!("../../examples/json_encode.jx"));
    success(isolated(&p, &["build", "main.jx", "-o", "app"]));
    fs::remove_file(p.0.join("main.jx")).unwrap();
    for args in [vec![], vec!["京都", "东\"京", "a\nb", "🙂", ""]] {
        let encoded = success(
            Command::new(p.0.join("app"))
                .env_clear()
                .args(&args)
                .output()
                .unwrap(),
        );
        // Decode independently to verify that command-line UTF-8 and control
        // characters survive the standalone writer without a JX runtime.
        success(
            Command::new("python3")
                .args(["-IBc", "import json,sys; names=sys.argv[2:]; assert json.loads(sys.argv[1]) == dict(count=len(names), names=names, note=None)"])
                .arg(encoded)
                .args(args)
                .output()
                .unwrap(),
        );
    }
}

#[test]
fn json_stringify_preserves_shared_records_key_order_and_snapshots() {
    compare(
        "jx-json-shared",
        r#"import {stringify as encode, has} from "std.json"
struct Stop {name:string,n:i32}
let calls = 0
const a = Stop{name:"东京",n:2}
const o = {first:a,second:a,rows:[[1,2],[3,4]],note:null}
fn get(){calls++;return o}
const old=encode(get())
a.n++
o.ok=true
print(old, JSON.stringify(o), calls)
print(has(o,"note"), JSON.stringify(o.none))
class User { stringify(v:i32):i32 => v+1 }
fn show(JSON:User):i32 => JSON.stringify(3)
print(show(User()))"#,
        concat!(
            r#"{"first":{"name":"东京","n":2},"second":{"name":"东京","n":2},"rows":[[1,2],[3,4]],"note":null} "#,
            r#"{"first":{"name":"东京","n":3},"second":{"name":"东京","n":3},"rows":[[1,2],[3,4]],"note":null,"ok":true}"#,
            " 1\ntrue null\n4\n"
        ),
        None,
    );
}

#[test]
fn json_stringify_matches_unicode_escapes_and_number_boundaries() {
    compare(
        "jx-json-values",
        concat!(
            "const s=\"\0\u{1f}\u{7f}\u{80}\u{9f}\u{a0}\u{2028}\u{2029}€🐷\"\n",
            r#"const out=JSON.stringify(s)
print(out,out.length,JSON.stringify("a\"\\/\n"))
print(JSON.stringify([9223372036854775807,-9223372036854775808]))
print(JSON.stringify([0.0,-0.0,1.0,5e-324,1e-4,1e-5,1e16,1e15,1.7976931348623157e308]))"#,
        ),
        concat!(
            r#""\u0000\u001f\u007f\u0080\u009f"#,
            "\u{a0}",
            r#"\u2028\u2029€🐷" 47 "a\"\\/\u000a""#,
            "\n[9223372036854775807,-9223372036854775808]\n",
            "[0.0,-0.0,1.0,5e-324,0.0001,1e-5,1e16,1000000000000000.0,1.7976931348623157e308]\n"
        ),
        None,
    );
}

#[test]
fn json_stringify_limits_and_cleanup_match_the_vm() {
    compare(
        "jx-json-depth",
        "let v={}\nfor i in 0..63 { v={x:v} }\nprint(JSON.stringify(v).length)\nprint(JSON.stringify({v}))",
        "380\n",
        Some("4:12: JSON.stringify nesting limit exceeded"),
    );
    compare(
        "jx-json-visits",
        "let v={}\nfor i in 0..17 { v={a:v,b:v} }\nprint(JSON.stringify({v}).length)\nprint(JSON.stringify({v,b:1}))",
        "1703931\n",
        Some("4:12: JSON.stringify value limit exceeded"),
    );
    compare(
        "jx-json-bytes",
        "let s=\"a\"\nfor i in 0..24 { s+=s }\nprint(JSON.stringify(s.slice(2,s.length)).length)\nprint(JSON.stringify(s.slice(1,s.length)))",
        "16777216\n",
        Some("4:12: JSON output exceeds 16 MiB"),
    );
    compare(
        "jx-json-float",
        "fn run():i32 {\n    defer print(\"cleanup\")\n    print(JSON.stringify({bad:1/0}))\n    return 0\n}\nrun()",
        "cleanup\n",
        Some("3:16: JSON.stringify expects finite numbers"),
    );
    compare(
        "jx-json-private",
        "import {Vector} from 'std.collections'\nprint(JSON.stringify(Vector<i32>()))",
        "",
        Some("2:12: JSON.stringify does not support private fields"),
    );
}

#[test]
fn compound_write_captures_the_original_receiver_and_value_once() {
    compare(
        "jx-object-target",
        r#"
        const saved = { value: 4 };
        const obj = { fn: [saved], length: 1, };
        let calls = 0;
        function target() { calls += 1; return obj; }
        function index() { calls += 10; return 0; }
        function rhs() {
            saved.value = 50;
            obj.fn[0] = { value: 100 };
            calls += 100;
            return 2;
        }
        target().fn[index()].value += rhs();
        obj.length *= 3;
        obj.added = { old: saved, empty: {} };
        console.log(calls, saved.value, obj.length, obj.missing, obj.missing == null);
        console.log(obj, obj.added.old == saved, obj.added.old == { value: 6 });
    "#,
        concat!(
            "111 6 3 null true\n",
            "{fn: [{value: 100}], length: 3, added: {old: {value: 6}, empty: {}}} true false\n",
        ),
        None,
    );
}

#[test]
fn destructuring_reads_missing_keys_without_inserting_them() {
    compare(
        "jx-object-destructure",
        r#"
        const x=1
        const obj={x,y:"hi"}
        const {x:old,y:label,missing}=obj
        obj.x=7
        let a=old
        let b=missing;
        ({x:a, y:b}=obj)
        print(old,label,missing,a,b,obj)
    "#,
        "1 hi null 7 hi {x: 7, y: hi}\n",
        None,
    );
}

#[test]
fn shared_objects_keep_key_order_and_replacing_fields_preserves_snapshots() {
    compare(
        "jx-object-share",
        r#"
        const item={v:2}
        const holder={first:item,second:item}
        const {first:alias,missing}=holder
        const snap=String(holder)
        alias.v="老"
        alias.v+="师"
        alias.ok=true
        alias.answer=42
        alias.ok=false
        item.extra=null
        print(snap, holder)
        print(alias==item,holder.second==alias,missing,holder.none==null,item.extra==missing)
        print(alias.v=="老师",alias.v!="老",alias.answer==42,alias.answer!=43)
        holder.first={v:9}
        print(holder, alias.v)
    "#,
        concat!(
            "{first: {v: 2}, second: {v: 2}} ",
            "{first: {v: 老师, ok: false, answer: 42, extra: null}, ",
            "second: {v: 老师, ok: false, answer: 42, extra: null}}\n",
            "true true null true true\ntrue true true true\n",
            "{first: {v: 9}, second: {v: 老师, ok: false, answer: 42, extra: null}} 老师\n",
        ),
        None,
    );
}

#[test]
fn property_equality_uses_numeric_values_and_string_contents() {
    compare(
        "jx-object-equality",
        r#"
        const o={x:1,s:"hello",b:true}
        print(o.x==1,1==o.x,o.x=="1",o.x==o.b,o.x==1.0)
        print(o.s=="hello","hello"==o.s,o.s=="hell"+"o",o.s==o.x)
        print(o.x!=null,o.missing==null,null==o.missing,o.missing!=o.s)
        o.x=2.5
        print(o.x==2.5,o.x==2,o)
        const p={i:-1,l:i64(-1),f:-1.0,n:0/0,w:4294967295,z:-0.0}
        print(p.i==p.l,p.l==p.i,p.i==p.f,p.f==p.i,p.i==p.w,p.w==p.i)
        print(p.n==p.n,p.n!=p.n,p.z==0,p.z==0.0)
    "#,
        concat!(
            "true true false false true\ntrue true true false\n",
            "true true true true\ntrue false {x: 2.5, s: hello, b: true}\n",
            "true true true true false false\nfalse true true true\n",
        ),
        None,
    );
}

#[test]
fn deep_equal_matches_nested_keys_by_name_and_distinguishes_absent_fields() {
    compare(
        "jx-object-deep-keys",
        r#"
        import {deepEqual} from "std.compare"
        const leaf={x:1,y:"hi"}
        const a={k:leaf,rows:[leaf],ok:true}
        const b={ok:true,rows:[{y:"h"+"i",x:1}],k:{y:"hi",x:1}}
        print(deepEqual(a,b),deepEqual(b,a),deepEqual(a.rows,b.rows))
        leaf.x=2
        print(deepEqual(a,b),deepEqual(a.rows,b.rows))
        const one={x:null}
        const two={y:null}
        print(deepEqual(one,{}),deepEqual(one,two),deepEqual(one,{x:null}),deepEqual(one.x,null))
    "#,
        "true true true\nfalse false\nfalse false true true\n",
        None,
    );
}

#[test]
fn deep_equal_compares_boxed_numbers_and_visits_nan_even_in_shared_arrays() {
    compare(
        "jx-object-deep-numbers",
        r#"
        import {deepEqual} from "std.compare"
        const p={n:-1}
        print(deepEqual(p.n,-1),deepEqual(i64(-1),p.n),deepEqual(p.n,-1.0),deepEqual(p.n,true))
        const nums:f64[]=[-0.0,1/0,2.5]
        const clone:f64[]=[0.0,1/0,2.5]
        const aa={nums}
        const bb={nums:clone}
        print(deepEqual(aa,bb),deepEqual(aa.nums,clone))
        nums[2]=0/0
        clone[2]=0/0
        print(deepEqual(aa,bb),deepEqual(aa,aa),deepEqual(aa.nums,clone))
    "#,
        "true true true false\ntrue true\nfalse false false\n",
        None,
    );
}

#[test]
fn deep_equal_charges_one_visit_per_value_including_the_array_and_object() {
    // The implementation's box for the array is not a source-level value.
    compare(
        "jx-object-deep-limit",
        r#"import {deepEqual} from "std.compare"
const values:i32[]=[]
for i in 0..65534 {values.push(i)}
const a={values}
const b={values}
print(deepEqual(a,b))
values.push(7)
errdefer print("cleanup")
print(deepEqual(a,b))"#,
        "true\ncleanup\n",
        Some("9:7: deep comparison limit exceeded"),
    );
}

#[test]
fn compound_updates_use_the_current_numeric_type() {
    compare(
        "jx-object-promote",
        r#"
        const a={x:1}
        a.x+=0.25
        print(a)
        a.x+=1
        print(a)
    "#,
        "{x: 1.25}\n{x: 2.25}\n",
        None,
    );
}

#[test]
fn unary_operators_use_the_current_field_width() {
    compare(
        "jx-object-negate",
        "const p={x:1}\np.x+=0.5\nprint(p.x,-p.x)",
        "1.5 -1.5\n",
        None,
    );
    compare(
        "jx-object-complement",
        "const p={x:1}\np.x=i64(4294967296)\nprint(~p.x)",
        "-4294967297\n",
        None,
    );
}

#[test]
fn annotations_and_explicit_conversions_follow_numeric_replacements() {
    compare(
        "jx-object-typed",
        "const p={x:1}\np.x+=0.5\nconst n:f64=p.x\nprint(n)",
        "1.5\n",
        None,
    );
    compare(
        "jx-object-conversions",
        r#"
        const p={x:1}
        p.x+=0.5
        print(f64(p.x))
        p.x+=0.5
        print(i32(p.x),i64(p.x))
        p.x=i64(4294967296)
        print(f64(p.x))
        p.x=-1
        print(i64(p.x))
    "#,
        "1.5\n2 2\n4294967296\n-1\n",
        None,
    );
}

#[test]
fn invalid_numeric_conversions_unwind_once_at_the_call_site() {
    for (update, value) in [("p.x+=0.5", "1.5"), ("p.x=i64(4294967296)", "4294967296")] {
        compare(
            "jx-object-conversion-error",
            &format!(
                r#"const p={{x:1}}
defer print("outer",p)
errdefer print("failed",p)
{update}
print(i32(p.x))"#
            ),
            &format!("failed {{x: {value}}}\nouter {{x: {value}}}\n"),
            Some("5:7: expected an in-range i32 integer"),
        );
    }
}

#[test]
fn length_and_index_follow_array_to_string_replacement() {
    compare(
        "jx-object-length",
        "const p={x:[1,2,3]}\nprint(p.x.length)\np.x=\"ab\"\nprint(p.x.length)",
        "3\n2\n",
        None,
    );
    compare(
        "jx-object-index",
        "const p={x:[1,2,3]}\nprint(p.x[0])\np.x=\"ab\"\nprint(p.x[0])",
        "1\na\n",
        None,
    );
}

#[test]
fn two_objects_can_store_different_array_layouts_under_the_same_key() {
    compare(
        "jx-object-array-layout",
        "const a={x:[3.5]}\nconst b={x:[1]}\nprint(a.x[0],b.x[0])",
        "3.5 1\n",
        None,
    );
}

#[test]
fn same_key_record_writes_use_the_actual_field_offset() {
    compare(
        "jx-object-record-write",
        r#"
        struct A { v:i32 }
        struct B { w:bool, v:i32 }
        const a={x:A{v:1}}
        const b={x:B{w:true,v:4}}
        a.x.v+=2
        b.x.v+=3
        print(a,b)
    "#,
        "{x: A {v: 3}} {x: B {w: true, v: 7}}\n",
        None,
    );
}

#[test]
fn same_key_array_writes_respect_each_element_width() {
    compare(
        "jx-object-array-write",
        r#"
        const a={x:[1.5]}
        const b={x:[1]}
        a.x[0]+=0.25
        b.x[0]+=1
        print(a,b)
    "#,
        "{x: [1.75]} {x: [2]}\n",
        None,
    );
}

#[test]
fn fixed_array_writes_through_objects_cannot_silently_widen_a_new_element() {
    // The VM can replace a raw element with an i32. The independent ELF
    // must report the incompatible write before a later read uses its width.
    let p = Project::new("jx-object-inferred-array");
    for (source, vm_error) in [
        (
            "const xs=[i64(1)]\nconst o={xs}\no.xs[0]=-1\nprint(xs[0]>>>1)",
            false,
        ),
        (
            "const o={xs:[i64(1)]}\nconst alias=o.xs\nalias[0]=-1\nprint(alias[0]>>>1)",
            false,
        ),
        (
            "const xs=[1.5]\nconst o={xs}\no.xs[0]=1\nprint(xs[0]+2147483647)",
            true,
        ),
    ] {
        let vm = p.run(source);
        if vm_error {
            assert!(vm.stdout.is_empty());
            failure(vm, "main.jx:4:12: i32 overflow");
        } else {
            assert_eq!(success(vm), "2147483647\n");
        }
        success(compile(&p));
        let out = p.app();
        assert!(out.stdout.is_empty(), "{source}");
        failure(
            out,
            "main.jx:3:1: JX backend: cannot change the element type of an inferred fixed array; add an explicit array type",
        );
        fs::remove_file(p.0.join("app")).unwrap();
    }
}

#[test]
fn fixed_array_properties_keep_explicit_constraints_across_aliases_and_calls() {
    compare(
        "jx-object-typed-array",
        r#"
const xs:[i64;1]=[1]
const ys:[f64;1]=[1.5]
const o={xs,ys}
const alias=o.xs
alias[0]=-1
o.ys[0]=1
print(xs[0]>>>1,ys[0]+2147483647)
"#,
        "9223372036854775807 2147483648\n",
        None,
    );
    compare(
        "jx-object-constrained-after-boxing",
        "fn bind(a:[i64;1]):i32=>0\nconst xs=[i64(1)]\nconst o={xs}\nbind(xs)\no.xs[0]=-1\nprint(xs[0]>>>1)",
        "9223372036854775807\n",
        None,
    );
}

#[test]
fn fixed_array_properties_check_bounds_before_element_type() {
    compare(
        "jx-object-bounds-first",
        "const o={xs:[1]}\no.xs[2]=\"hi\"\nprint(o)",
        "",
        Some("2:1: index out of bounds"),
    );
}

#[test]
fn fixed_array_properties_resolve_forward_calls_in_initializers_and_writes() {
    for source in [
        "const o={xs:values()}\nfn values()=>[1]\nprint(o.xs[0])",
        "const o={}\no.xs=values()\nfn values()=>[1]\nprint(o.xs[0])",
        "const o={}\nmake().xs=[1]\nfn make()=>o\nprint(o.xs[0])",
    ] {
        compare("jx-object-forward-array", source, "1\n", None);
    }
}

#[test]
fn push_and_pop_use_the_dynamic_row_under_the_shared_key() {
    compare(
        "jx-object-array-methods",
        r#"
        const row:f64[]=[1.5]
        const a={x:row}
        const b={x:[1]}
        a.x.push(3.25)
        print(a.x.pop(),a,b)
    "#,
        "3.25 {x: [1.5]} {x: [1]}\n",
        None,
    );
}

#[test]
fn rhs_rebinding_and_type_changes_preserve_the_receiver_and_left_value() {
    compare(
        "jx-object-rhs",
        r#"
        let a={x:1}
        const b=a
        fn h():i32 {a={x:9};return 2}
        a.x=h()
        print(a,b)
        const o={k:1}
        fn f():i32 {o.k="s";return 2}
        print(o.k+f(),o.k)
    "#,
        "{x: 9} {x: 2}\n3 s\n",
        None,
    );
}

#[test]
fn index_evaluation_retains_the_original_receiver_without_replaying_calls() {
    compare(
        "jx-object-index-effects",
        r#"
        const p={x:[11,22,33]}
        let calls=0
        fn read() {calls+=1;return p}
        fn index():i32 {calls+=10;p.x="中文";return 1}
        print(read().x.length,calls)
        print(read().x[index()],calls)
        print(read().x.length,read().x[1],calls)
    "#,
        "3 1\n22 12\n2 文 14\n",
        None,
    );
    compare(
        "jx-object-index-error",
        r#"const p={x:[11,22,33]}
let calls=0
fn read() {calls+=1;return p}
fn index():i32 {calls+=10;p.x="中文";return 3}
errdefer print("failed",p)
print(read().x[index()])"#,
        "failed {x: 中文}\n",
        Some("6:23: index out of bounds"),
    );
}

#[test]
fn dynamic_index_errors_and_numeric_boundaries_preserve_evaluation_order() {
    compare(
        "jx-object-index-number",
        r#"const p={x:[10,20,30],s:"甲乙丙",i:-0.0}
print(p.x[p.i],p.s[p.i])
p.i=2.0
print(p.x[p.i],p.s[p.i])
p.x[p.i]=99
print(p.x)"#,
        "10 甲\n30 丙\n[10, 20, 99]\n",
        None,
    );

    let array = "array index must be an integer";
    let string = "string index must be an integer";
    let bounds = "index out of bounds";
    for (receiver, index, message) in [
        ("false", r#""x""#, "cannot index non-array"),
        ("[1]", "false", array),
        (r#""a""#, "false", string),
        ("[1]", "1.25", array),
        ("[1]", "0/0", array),
        (r#""a""#, "0/0", string),
        ("[1]", "2147483648.0", bounds),
        ("[1]", "1e300", bounds),
        (r#""a""#, "1e300", bounds),
    ] {
        compare(
            "jx-object-index-invalid",
            &format!("const p={{x:{receiver},i:{index}}}\nprint(p.x[p.i])"),
            "",
            Some(&format!("2:14: {message}")),
        );
    }

    // A plain store validates the target after the RHS. A compound
    // update must read the old value before it can evaluate the RHS.
    for (op, stdout, column) in [("=", "hello\n", 1), ("+=", "", 8)] {
        compare(
            "jx-object-index-invalid-store",
            &format!(
                r#"const p={{x:[1],i:false}}
fn rhs():i32 {{print("hello");return 1}}
p.x[p.i]{op}rhs()"#
            ),
            stdout,
            Some(&format!("3:{column}: {array}")),
        );
    }
}

#[test]
fn boolean_properties_work_in_positive_and_negated_conditions() {
    compare(
        "jx-object-truth",
        r#"
        const a={ok:true,n:1}
        if a.ok {print(a.n)}
        a.ok=false
        if !a.ok {print(a)}
    "#,
        "1\n{ok: false, n: 1}\n",
        None,
    );
}

#[test]
fn missing_values_fail_where_used_and_leave_no_new_fields() {
    compare(
        "jx-object-missing-update",
        r#"const a={}
errdefer print("failed",a)
a.x+=1"#,
        "failed {}\n",
        Some("3:4: expected a number"),
    );
    compare(
        "jx-object-missing-receiver",
        "const o={}\nerrdefer print(o)\nprint(o.absent.x)",
        "{}\n",
        Some("3:16: property 'x' not found"),
    );
}

#[test]
fn repeated_replacement_keeps_the_original_child_reachable() {
    compare(
        "jx-object-replace",
        r#"
        const o={v:{x:-1}}
        const alias=o
        const saved=o.v
        for i in 0..4096 {
            o.v={x:i}
            alias.tag="A"+"B"
        }
        print(o,alias.v.x,saved)
    "#,
        "{v: {x: 4095}, tag: AB} 4095 {x: -1}\n",
        None,
    );
}

#[test]
fn overflow_preserves_the_last_successful_value_for_defer() {
    compare(
        "jx-object-overflow",
        r#"fn work(n:i32):i32 {
 const o={v:0}
 defer print(o)
 o.v=2147483647
 o.v+=n
 return o.v
}
print(work(0))
print(work(1))"#,
        "{v: 2147483647}\n2147483647\n{v: 2147483647}\n",
        Some("5:5: i32 overflow"),
    );
}

#[test]
fn cyclic_inserts_and_replacements_leave_prior_fields_intact_for_cleanup() {
    for (name, source, stdout, line) in [
        (
            "jx-object-self",
            r#"const obj={x:1}
defer print("outer",obj)
errdefer print("failed",obj)
obj.self=obj
print("unreachable")"#,
            "failed {x: 1}\nouter {x: 1}\n",
            4,
        ),
        (
            "jx-object-indirect",
            r#"const obj={x:1}
const other={ref:obj}
defer print("outer",obj)
errdefer print("failed",other)
obj.x=other"#,
            "failed {ref: {x: 1}}\nouter {x: 1}\n",
            5,
        ),
        (
            "jx-object-through-array",
            r#"const obj={}
defer print("outer",obj)
errdefer print("failed",obj)
obj.child={objects:[obj]}"#,
            "failed {}\nouter {}\n",
            4,
        ),
    ] {
        compare(
            name,
            source,
            stdout,
            Some(&format!(
                "{line}:5: property assignment would create a cycle"
            )),
        );
    }
    compare(
        "jx-object-array-cycle",
        "const o={}\nconst row=[o]\ndefer print(row)\nrow[0]={r:row}",
        "[{}]\n",
        Some("4:1: array assignment would create a cycle"),
    );
}

#[test]
fn empty_returns_and_absent_properties_share_null() {
    compare(
        "null-returns",
        r#"
        fn pick(b: bool) => b ? 42 : null
        fn end() {}
        fn early() { return; }
        fn maybe(flag: bool) { if flag { return 42 } }
        fn text(flag: bool) { if flag { return "ok" } return null }
        fn array(flag: bool) { if flag { return; } return [1,2] }
        class Log(n: i32 = 0) { tick() { n++ } }
        const log = Log()
        const value = log.tick()
        const obj = {x: null}
        print(pick(false), pick(true), false ? null : "s", false ? [1] : null)
        print(end(), early(), obj.missing, value, log.n)
        print(maybe(true), maybe(false), text(true), text(false))
        print(array(true), array(false), obj.x == end(), obj.missing == early())
        "#,
        "null 42 s null\nnull null null null 1\n42 null ok null\nnull [1, 2] true true\n",
        None,
    );
}

#[test]
fn json_parse_reads_new_documents_without_source_or_runtime() {
    let p = Project::new("jx-json-input");
    p.write(
        "main.jx",
        r#"import { arg } from "std.process"
import { parse, stringify } from "std.json"
const text, error = arg(0)
if error == null { print(stringify(parse(text))) }"#,
    );
    success(isolated(&p, &["build", "main.jx", "-o", "app"]));
    fs::remove_file(p.0.join("main.jx")).unwrap();
    let run = |text: &str| {
        Command::new(p.0.join("app"))
            .env_clear()
            .arg(text)
            .output()
            .unwrap()
    };
    for (input, expected) in [
        ("null", "null"),
        (
            r#"{"\u0061":1,"a b":true,"":"\uD83C\uDFAF"}"#,
            r#"{"a":1,"a b":true,"":"🎯"}"#,
        ),
        (
            r#"[{}, [], true, false, null, ""]"#,
            r#"[{},[],true,false,null,""]"#,
        ),
        (
            "[-9223372036854775808,9007199254740993,9223372036854775807,-0,5e-324,1.7976931348623157e308]",
            "[-9223372036854775808,9007199254740993,9223372036854775807,-0.0,5e-324,1.7976931348623157e308]",
        ),
    ] {
        assert_eq!(success(run(input)), format!("{expected}\n"));
    }
    let text = format!("{}0{}", "[".repeat(64), "]".repeat(64));
    assert_eq!(success(run(&text)), format!("{text}\n"));
    failure(
        run(&format!("[{text}]")),
        "JSON.parse at byte 64: nesting limit exceeded",
    );
    let out = run(r#"{"保密":}"#);
    assert!(!String::from_utf8_lossy(&out.stderr).contains("保密"));
    failure(out, "JSON.parse at byte 10: expected a JSON value");
}

#[test]
fn json_parse_reuses_heap_and_keeps_computed_keys_alive() {
    compare(
        "jx-json-reuse",
        r#"import {deepEqual} from "std.compare"
const doc=JSON.parse('{"a":null,"row":[1,2]}')
for i in 0..1000 {
    const key=JSON.parse('"\\u006b"')
    doc[key]=JSON.parse('{"b":1,"c":[false,"京都",null]}')
    doc.k.b+=1
}
doc["row"][1]=doc.k.c[1]
print(doc["k"].b, JSON.has(doc,"k"), doc.row[1])
print(deepEqual(doc.k,JSON.parse('{"c":[false,"京都",null],"b":2}')))
print(deepEqual(doc.k,JSON.parse('{"d":[false,"京都",null],"b":2}')))
print(JSON.stringify(doc))"#,
        "2 true 京都\ntrue\nfalse\n{\"a\":null,\"row\":[1,\"京都\"],\"k\":{\"b\":2,\"c\":[false,\"京都\",null]}}\n",
        None,
    );
}

#[test]
fn json_parse_binding_checks_lengths_and_cleans_up_on_error() {
    compare(
        "jx-json-wide",
        r#"struct Reading { temp:f64, label:string, id:i64, active:bool }
const r:Reading=JSON.parse('{"label":"京都","temp":1.25,"active":true,"id":9007199254740993}')
print(r.temp,r.label,r.id,r.active)
r.temp=2.25
print(JSON.stringify(r))"#,
        "1.25 京都 9007199254740993 true\n{\"temp\":2.25,\"label\":\"京都\",\"id\":9007199254740993,\"active\":true}\n",
        None,
    );
    compare(
        "jx-json-fixed",
        r#"struct Row { labels:[string;2], enabled:bool, ids:i64[] }
const row:Row=JSON.parse('{"ids":[1,9007199254740993],"labels":["A","B"],"enabled":true}')
row.ids.push(3)
print(row.labels[1],JSON.stringify(row))"#,
        "B {\"labels\":[\"A\",\"B\"],\"enabled\":true,\"ids\":[1,9007199254740993,3]}\n",
        None,
    );
    compare(
        "jx-json-untyped",
        "const a=JSON.parse(\"[]\")\na.push(1)",
        "",
        Some("2:3: method 'push' requires a dynamic array (T[])"),
    );
    compare(
        "jx-json-failed-bind",
        r#"fn read():i32 {
    defer print("cleanup")
    const xs:[i32;2]=JSON.parse("[1]")
    return xs[0]
}
read()"#,
        "cleanup\n",
        Some("3:5: expected array of length 2, got 1"),
    );
}

#[test]
fn json_parse_enforces_input_and_value_limits() {
    compare(
        "jx-json-max-input",
        "let s=\" \"\nfor i in 0..24 { s+=s }\nprint(JSON.parse(s.slice(1,s.length)+\"0\"))\nprint(JSON.parse(s+\"0\"))",
        "0\n",
        Some("4:12: JSON input exceeds 16 MiB"),
    );
    compare(
        "jx-json-max-values",
        "let text=\"0,\"\nfor i in 0..18 { text+=text }\nprint(JSON.parse(\"[\"+text+\"0]\"))",
        "",
        Some("3:12: JSON.parse at byte 524287: value limit exceeded"),
    );
}

#[test]
fn json_file_reader_preserves_bytes_and_reports_only_the_error() {
    let p = Project::new("jx-json-read-file");
    p.write("main.jx", include_str!("../../examples/json_read.jx"));
    success(isolated(
        &p,
        &["--diagnostic=json", "build", "main.jx", "-o", "app"],
    ));
    fs::remove_file(p.0.join("main.jx")).unwrap();
    let run = || {
        Command::new(p.0.join("app"))
            .env_clear()
            .current_dir(&p.0)
            .arg("doc.json")
            .output()
            .unwrap()
    };
    p.write("doc.json", r#"{ "name": "京都", "id": 9007199254740993 }"#);
    assert_eq!(
        success(run()),
        "{\"name\":\"京都\",\"id\":9007199254740993}\n"
    );
    p.write("doc.json", r#"{"保密":}"#);
    let error = run();
    assert_eq!(error.status.code(), Some(1));
    assert!(error.stdout.is_empty());
    let stderr = String::from_utf8(error.stderr).unwrap();
    assert!(!stderr.contains("保密"));
    assert_eq!(stderr.lines().count(), 1);
    assert!(
        stderr.contains(r#""message":"JSON.parse at byte 10: expected a JSON value""#),
        "{stderr}"
    );
}
