//! Public compiler/ELF contract. Neither the build nor the generated program
//! can find a toolchain, JX runtime or interpreter through PATH.
use super::*;

#[path = "machine_float_arrays.rs"]
mod float_arrays;

fn compare(p: &Project, expected: &[u8]) {
    let reference = p.both();
    assert!(reference.status.success(), "{reference:?}");
    assert_eq!(reference.stdout, expected);
    for flag in ["--jit", "--jit-hot=2"] {
        assert_eq!(
            success(isolated(p, &["run", "main.jx", flag])).as_bytes(),
            expected
        );
    }
    success(compile(p));
    let result = p.app();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, expected);
    assert!(result.stderr.is_empty());
}

fn check_inferred_elf(name: &str, source: &str, expected: &str) {
    let p = Project::new(name);
    let vm = success(p.run(source));
    assert_eq!(vm, expected);
    success(isolated(&p, &["build", "main.jx", "-o", "app"]));
    fs::remove_file(p.0.join("main.jx")).unwrap();
    assert_eq!(success(p.app()), vm);
}

#[test]
fn inferred_returns_and_conditional_arguments_preserve_selected_types() {
    check_inferred_elf(
        "jx-choice-returns",
        r#"fn choose(flag:bool) {
    if flag {return "hi"}
    return 4294967296
}
fn id(x)=>x
fn show(flag:bool) {
    const x=id(choose(flag))
    const y=id(flag ? false : "ok")
    print(x,y)
}
show(true)
show(false)
print(choose(false),choose(true))
"#,
        "hi false\n4294967296 ok\n4294967296 hi\n",
    );
}

#[test]
fn nested_conditional_properties_evaluate_only_the_selected_branch() {
    check_inferred_elf(
        "jx-choice-lazy",
        r#"fn mark(x) {print("selected",x);return x}
fn pick(outer:bool,inner:bool) {
    const obj={value:outer ? (inner ? mark(7) : mark("ok")) : mark(false)}
    print("value",obj.value)
}
pick(false,true)
pick(true,false)
pick(true,true)
"#,
        "selected false\nvalue false\nselected ok\nvalue ok\nselected 7\nvalue 7\n",
    );
}

#[test]
fn conditional_inference_handles_later_functions_defaults_and_empty_array_branches() {
    check_inferred_elf(
        "jx-choice-late",
        r#"fn choose(flag:bool)=>flag ? later() : "early"
fn defaults(flag:bool,value=flag ? 7 : "ok") {print("default",value)}
fn optional(flag:bool)=>flag ? [] : "skip"
fn later()=>42
print(choose(true),choose(false))
defaults(true)
defaults(false)
print(optional(true).length,optional(false))
"#,
        "42 early\ndefault 7\ndefault ok\n0 skip\n",
    );
}

#[test]
fn inferred_mixed_arrays_preserve_values_and_indexed_expressions() {
    check_inferred_elf(
        "jx-mixed-array-values",
        r#"const values=[1,"x",false,1.25,4294967296,null]
print(values,values.length)
for i in 0..values.length {print(i,values[i])}
print(values[0]+2,values[1].length,values[3]*2)
print(["left",7][1],[true,2,"third"][2])
"#,
        "[1, x, false, 1.25, 4294967296, null] 6\n\
         0 1\n1 x\n2 false\n3 1.25\n4 4294967296\n5 null\n3 1 2.5\n7 third\n",
    );
}

#[test]
fn inferred_mixed_arrays_evaluate_once_in_order_per_function_instance() {
    check_inferred_elf(
        "jx-mixed-array-calls",
        r#"fn mark(x) {print("mark",x);return x}
fn pair(x,y)=>[mark(x),mark(y)]
const a=pair(40+2,"a"+"b")
const b=pair(true,1.5)
const c=pair(3,4)
print(a,b,c)
print(a[0]+1,a[1].length,b[0],b[1]+1,c[0]+c[1])
"#,
        "mark 42\nmark ab\nmark true\nmark 1.5\nmark 3\nmark 4\n\
         [42, ab] [true, 1.5] [3, 4]\n43 2 true 2.5 7\n",
    );
}

#[test]
fn inferred_mixed_arrays_keep_nested_empty_arrays_and_shared_writes() {
    check_inferred_elf(
        "jx-mixed-array-alias",
        r#"const row=[1,"two"]
const rows=[[],row,["end",[]],true]
const alias=rows[1]
const old=alias[0]
alias[0]=false
row[1]=3
print(rows,old,rows[0].length,rows[2][1].length)
rows[1][0]="changed"
print(row,alias)
"#,
        "[[], [false, 3], [end, []], true] 1 0 0\n[changed, 3] [changed, 3]\n",
    );
}

#[test]
fn spread_literals_check_lengths_and_typed_array_boundaries() {
    check_inferred_elf(
        "jx-spread-typed",
        r#"fn extend(items:i32[]):i32[] => [0,...items,3]
const items=[1,2]
const fixed:[i32;3]=[0,...items]
const result=extend([...items])
result.push(4)
print(fixed,result)
try {const short:[i32;3]=[...items];print(short)} catch(e) {print("wrong length")}
print(JSON.stringify({a:1,...{a:2,b:3},a:4}))
"#,
        "[0, 1, 2] [0, 1, 2, 3, 4]\nwrong length\n{\"a\":4,\"b\":3}\n",
    );
}

#[test]
fn spread_literals_arrays_keep_mixed_values_and_empty_inputs() {
    check_inferred_elf(
        "jx-spread-arrays",
        r#"const a=[1,"two",null]
const b=[false,1.25,4294967296,[4]]
const values=[0,...a,...[],...b,3]
print(values.length,JSON.stringify(values))
print(JSON.stringify([...[]]))
const [first,second,last]=[...[8,9],...[],10]
print(first,second,last)
"#,
        "9 [0,1,\"two\",null,false,1.25,4294967296,[4],3]\n[]\n8 9 10\n",
    );
}

#[test]
fn spread_literals_objects_overwrite_in_place_in_first_key_order() {
    check_inferred_elf(
        "jx-spread-objects",
        r#"const a={z:1,x:2,keep:true}
const b={x:null,extra:4,z:false}
print(JSON.stringify({...a,x:3,...{},...b}))
print(JSON.stringify({...a,x:3}),JSON.stringify({...{}}))
print(JSON.stringify(a),JSON.stringify(b))
"#,
        concat!(
            "{\"z\":false,\"x\":null,\"keep\":true,\"extra\":4}\n",
            "{\"z\":1,\"x\":3,\"keep\":true} {}\n",
            "{\"z\":1,\"x\":2,\"keep\":true} {\"x\":null,\"extra\":4,\"z\":false}\n",
        ),
    );
}

#[test]
fn spread_literals_copy_top_level_slots_and_share_children() {
    check_inferred_elf(
        "jx-spread-alias",
        r#"const items=[1,{n:2}]
const obj={tag:"old",child:[3]}
const list=[...items]
const record={...obj}
list[0]=10
list[1].n=20
record.tag="new"
record.child[0]=30
print(JSON.stringify(items),JSON.stringify(list))
print(JSON.stringify(obj),JSON.stringify(record))
"#,
        concat!(
            "[1,{\"n\":20}] [10,{\"n\":20}]\n",
            "{\"tag\":\"old\",\"child\":[30]} {\"tag\":\"new\",\"child\":[30]}\n",
        ),
    );
}

#[test]
fn spread_literals_snapshot_each_operand_once_before_the_next_expression() {
    check_inferred_elf(
        "jx-spread-order",
        r#"const items=[1,2]
const obj={x:3}
fn readItems() {print("array",items[0]);return items}
fn readObj() {print("object",obj.x);return obj}
fn changeItems() {print("change array");items[0]=9;return 0}
fn changeObj() {print("change object");obj.x=8;obj.y=7;return 4}
const list=[...readItems(),changeItems(),...readItems()]
const record={...readObj(),mid:changeObj()}
print(JSON.stringify(list),JSON.stringify(record),JSON.stringify(obj))
"#,
        concat!(
            "array 1\nchange array\narray 9\nobject 3\nchange object\n",
            "[1,2,0,9,2] {\"x\":3,\"mid\":4} {\"x\":8,\"y\":7}\n",
        ),
    );
}

#[test]
fn spread_literals_accept_parsed_arrays_and_non_identifier_object_keys() {
    check_inferred_elf(
        "jx-spread-json",
        r#"const data=JSON.parse('{"items":[1,null,"a"],"obj":{"a-b":2,"x":3,"":false}}')
const merged={x:0,...data.obj,end:true}
print(JSON.stringify([false,...data.items,5]))
print(JSON.has(merged,"a-b"),JSON.stringify(merged))
"#,
        "[false,1,null,\"a\",5]\ntrue {\"x\":3,\"a-b\":2,\"\":false,\"end\":true}\n",
    );
}

#[test]
fn spread_literals_failed_operands_skip_later_expressions_and_writes() {
    check_inferred_elf(
        "jx-spread-failure",
        r#"fn later() {print("unexpected");return 1}
let xs=[9]
let obj={keep:true}
try {xs=[0,...JSON.parse("null"),later()]} catch(e) {print("array error")}
try {obj={first:0,...JSON.parse("[]"),x:later()}} catch(e) {print("object error")}
print(JSON.stringify(xs),JSON.stringify(obj))
"#,
        "array error\nobject error\n[9] {\"keep\":true}\n",
    );
}

#[test]
fn variadic_sum_accepts_zero_direct_and_spread_arguments() {
    check_inferred_elf(
        "jx-variadic-sum",
        r#"fn sum(...values) {
    let total=0
    for value in values {total+=value}
    return total
}
const xs=[4,5,6]
print(sum(),sum(...[]),sum(7),sum(1,2,3),sum(...xs))
print(sum(1,...xs,2,...JSON.parse("[3,4]"),5))
"#,
        "0 0 7 6 15\n30\n",
    );
}

#[test]
fn variadic_prefix_binds_before_collecting_mixed_tail_values() {
    check_inferred_elf(
        "jx-variadic-prefix",
        r#"fn show(first,...tail) {print(first,tail.length,JSON.stringify(tail))}
show("only")
show("direct",null,false,1.25,4294967296,[1,2],{n:3})
const row=JSON.parse('[42,"text",null]')
show(...[],...row,5)
"#,
        concat!(
            "only 0 []\n",
            "direct 6 [null,false,1.25,4294967296,[1,2],{\"n\":3}]\n",
            "42 3 [\"text\",null,5]\n",
        ),
    );
}

#[test]
fn variadic_spread_fills_fixed_positional_parameters() {
    check_inferred_elf(
        "jx-variadic-fixed",
        r#"fn pair(a,b) => [a,b]
const xs=[7,8]
const parsed=JSON.parse('[null,"ok"]')
print(JSON.stringify(pair(...xs)))
print(JSON.stringify(pair(...parsed)))
print(JSON.stringify(pair(...[1],...[],2)))
print(JSON.stringify(pair(3,...[4])))
"#,
        "[7,8]\n[null,\"ok\"]\n[1,2]\n[3,4]\n",
    );
}

#[test]
fn variadic_spreads_snapshot_each_argument_once_in_source_order() {
    check_inferred_elf(
        "jx-variadic-order",
        r#"const xs=[1,2]
fn read() {print("read",xs[0]);return xs}
fn change() {print("change");xs[0]=9;return 0}
fn show(first,...tail) {print("call",first,JSON.stringify(tail))}
show(...read(),change(),...read(),3)
"#,
        "read 1\nchange\nread 9\ncall 1 [2,0,9,2,3]\n",
    );
}

#[test]
fn variadic_rest_copies_argument_slots_and_shares_nested_values() {
    check_inferred_elf(
        "jx-variadic-alias",
        r#"fn edit(...args) {
    args[0]=10
    args[1].n=20
    args[2][0]=30
    return args
}
const xs=[1,{n:2},[3]]
const result=edit(...xs)
print(JSON.stringify(xs),JSON.stringify(result))
"#,
        "[1,{\"n\":20},[30]] [10,{\"n\":20},[30]]\n",
    );
}

#[test]
fn variadic_invalid_spread_skips_later_arguments_and_callee() {
    check_inferred_elf(
        "jx-variadic-failure",
        r#"fn mark(x) {print("arg",x);return x}
fn show(...args) {print("call",args.length)}
try {show(mark(1),...JSON.parse("null"),mark(2))} catch(e) {print("caught")}
show(mark(3))
"#,
        "arg 1\ncaught\narg 3\ncall 1\n",
    );
}

#[test]
fn nullish_nested_properties_handle_missing_and_explicit_null() {
    check_inferred_elf(
        "jx-nullish-json",
        r#"fn name(obj) => obj?.user?.name ?? "guest"
const row=JSON.parse('{"user":{"name":"Ada"}}')
const empty=JSON.parse('{}')
const blank=JSON.parse('{"user":null}')
print(name(row),name(empty),name(blank),name(null))
print(JSON.has(empty,"user"),JSON.has(blank,"user"))
"#,
        "Ada guest guest guest\nfalse true\n",
    );
}

#[test]
fn nullish_short_circuit_skips_the_whole_continuous_chain() {
    check_inferred_elf(
        "jx-nullish-chain",
        r#"fn index() {print("index");return 0}
fn read(row) => row?.items[index()].value
print(null?.a.b,read(JSON.parse("null")))
print(read(JSON.parse('{"items":[{"value":42}]}')))
"#,
        "null null\nindex\n42\n",
    );
}

#[test]
fn nullish_optional_index_skips_keys_but_preserves_bounds_errors() {
    check_inferred_elf(
        "jx-nullish-index",
        r#"fn key(i) {print("key",i);return i}
const absent=JSON.parse("null")
const xs=JSON.parse('[7,null]')
print(absent?.[key(0)] ?? "none")
print(xs?.[key(0)],xs?.[key(1)] ?? 8)
try {print(xs?.[key(2)] ?? 9)} catch(e) {print(e)}
"#,
        "none\nkey 0\nkey 1\n7 8\nkey 2\nindex out of bounds\n",
    );
}

#[test]
fn nullish_coalescing_keeps_false_zero_and_empty_text() {
    check_inferred_elf(
        "jx-nullish-values",
        r#"const xs=JSON.parse('[false,0,"",null]')
for value in xs {print(JSON.stringify(value ?? "fallback"))}
print(false ?? true,0 ?? 7,("" ?? "default").length)
"#,
        "false\n0\n\"\"\n\"fallback\"\nfalse 0 0\n",
    );
}

#[test]
fn nullish_operands_run_once_in_order_until_a_value_is_found() {
    check_inferred_elf(
        "jx-nullish-order",
        r#"fn read(id,x) {print("read",id);return x}
fn fail() {print("unexpected");return 99}
const row=JSON.parse('{"n":0}')
print(read(1,row)?.n ?? fail())
print(read(2,null) ?? read(3,row)?.missing ?? read(4,"ok") ?? fail())
"#,
        "read 1\n0\nread 2\nread 3\nread 4\nok\n",
    );
}

#[test]
fn nullish_coalescing_binds_more_tightly_than_the_conditional() {
    check_inferred_elf(
        "jx-nullish-precedence",
        r#"fn label(flag) => flag ?? true ? "on" : "off"
print(label(false),label(null),label(true))
print(true ? null : 2 ?? 3)
print(false ? 1 : null ?? 2+3)
"#,
        "off on on\nnull\n5\n",
    );
}

#[test]
fn logic_short_circuits_in_source_order_and_evaluates_each_operand_once() {
    check_inferred_elf(
        "jx-logic-order",
        r#"fn mark(n,b) {print("mark",n);return b}
print(mark(1,false) && mark(2,true))
print(mark(3,true) || mark(4,false))
print(mark(5,true) && mark(6,false) || mark(7,true))
print(mark(8,false) || mark(9,false) && mark(10,true))
"#,
        "mark 1\nfalse\nmark 3\ntrue\nmark 5\nmark 6\nmark 7\ntrue\nmark 8\nmark 9\nfalse\n",
    );
}

#[test]
fn logic_requires_booleans_only_for_operands_that_run() {
    check_inferred_elf(
        "jx-logic-bool",
        r#"const xs=JSON.parse('[0,"",null,true,false]')
fn rhs() {print("unexpected");return true}
print(xs[4] && xs[0],xs[3] || xs[1])
try {print(xs[0] && rhs())} catch(e) {print("left and")}
try {print(xs[1] || rhs())} catch(e) {print("left or")}
try {print(xs[3] && xs[2])} catch(e) {print("right and")}
try {print(xs[4] || xs[0])} catch(e) {print("right or")}
"#,
        "false true\nleft and\nleft or\nright and\nright or\n",
    );
}

#[test]
fn logic_precedence_orders_comparisons_and_or_coalescing_and_conditionals() {
    check_inferred_elf(
        "jx-logic-precedence",
        r#"print(true || false && false,(true || false) && false)
print(1 < 2 && 2 == 2,(1 | 2) == 3 && true)
print(false ?? true || true,null ?? false || true)
print(true || false ? "yes" : "no",false && true ? 1 : 2)
"#,
        "true false\ntrue true\nfalse true\nyes 2\n",
    );
}

#[test]
fn logic_coalescing_assignment_preserves_non_null_bindings() {
    check_inferred_elf(
        "jx-logic-binding",
        r#"fn make() {print("make");return 42}
fn fill(x) {
    let local=x
    local ??= make()
    local ??= make()
    print(JSON.stringify(local))
}
let value=null
value ??= false
value ??= make()
print(value)
fill(null)
fill(0)
fill("")
fill(false)
"#,
        "false\nmake\n42\n0\n\"\"\nfalse\n",
    );
}

#[test]
fn logic_coalescing_field_assignment_keeps_the_original_receiver() {
    check_inferred_elf(
        "jx-logic-field",
        r#"const holder={row:{flag:false,score:null}}
const alias=holder.row
fn target() {print("target");return holder.row}
fn change() {print("change");holder.row={score:9};return 7}
target().flag ??= change()
target().score ??= change()
print(alias.flag,alias.score,holder.row.score)
print(JSON.has(alias,"newKey"))
alias.newKey ??= 0
alias.newKey ??= change()
print(JSON.has(alias,"newKey"),alias.newKey)
"#,
        "target\ntarget\nchange\nfalse 7 9\nfalse\ntrue 0\n",
    );
}

#[test]
fn logic_coalescing_index_assignment_checks_bounds_before_rhs_and_preserves_failures() {
    check_inferred_elf(
        "jx-logic-index",
        r#"const xs=JSON.parse('[null,0,null]')
const alias=xs
fn target() {print("target");return xs}
fn key(i) {print("key",i);return i}
fn fill() {print("fill");alias[0]=99;return 5}
fn fail() {print("fail");throw "stop"}
target()[key(0)] ??= fill()
target()[key(1)] ??= fill()
try {target()[key(3)] ??= fill()} catch(e) {print(e)}
try {target()[key(2)] ??= fail()} catch(e) {print(e)}
print(JSON.stringify(xs))
"#,
        concat!(
            "target\nkey 0\nfill\ntarget\nkey 1\ntarget\nkey 3\nindex out of bounds\n",
            "target\nkey 2\nfail\nstop\n[5,0,null]\n",
        ),
    );
}

#[test]
fn boolean_assignments_short_circuit_global_and_local_bindings() {
    check_inferred_elf(
        "jx-boolassign-binding",
        r#"fn mark(id,v) {print("mark",id);return v}
fn update(flag:bool) {
    let local:bool=flag
    local &&= mark(1,false)
    local &&= mark(2,true)
    local ||= mark(3,true)
    local ||= mark(4,false)
    print(local)
}
let value=false
value &&= mark(5,true)
value ||= mark(6,true) && false
print(value)
update(true)
update(false)
"#,
        "mark 6\nfalse\nmark 1\nmark 3\ntrue\nmark 3\ntrue\n",
    );
}

#[test]
fn boolean_field_assignments_capture_the_receiver_before_rhs_rebinding() {
    check_inferred_elf(
        "jx-boolassign-field",
        r#"const holder={row:{flag:true}}
const original=holder.row
fn target() {print("target");return holder.row}
fn replace() {print("replace");holder.row={flag:true};return false}
target().flag ||= replace()
target().flag &&= replace()
print(original.flag,holder.row.flag)
original.flag ||= true
print(original.flag)
"#,
        "target\ntarget\nreplace\nfalse true\ntrue\n",
    );
}

#[test]
fn boolean_index_assignments_capture_array_and_index_once_in_order() {
    check_inferred_elf(
        "jx-boolassign-index",
        r#"const holder={items:[false,true]}
const alias=holder.items
let position=0
fn target() {print("target");return holder.items}
fn key() {print("key",position);return position}
fn change() {print("change");position=1;holder.items=[false,false];return true}
target()[key()] &&= change()
target()[key()] ||= change()
print(JSON.stringify(alias),JSON.stringify(holder.items))
alias[key()] &&= false
print(JSON.stringify(alias))
"#,
        concat!(
            "target\nkey 0\ntarget\nkey 0\nchange\n",
            "[true,true] [false,false]\nkey 1\n[true,false]\n",
        ),
    );
}

#[test]
fn boolean_assignments_reject_non_boolean_targets_before_running_rhs() {
    check_inferred_elf(
        "jx-boolassign-left",
        r#"const row=JSON.parse('{"count":0,"items":[""]}')
fn rhs() {print("unexpected");return true}
try {row.count &&= rhs()} catch(e) {print("number")}
try {row.items[0] ||= rhs()} catch(e) {print("text")}
try {row.missing ||= rhs()} catch(e) {print("missing")}
print(row.count,JSON.stringify(row.items),JSON.has(row,"missing"))
"#,
        "number\ntext\nmissing\n0 [\"\"] false\n",
    );
}

#[test]
fn boolean_assignments_validate_only_selected_rhs_before_writing() {
    check_inferred_elf(
        "jx-boolassign-right",
        r#"const xs=JSON.parse('[true,false,0,null]')
let flag=xs[0]
flag ||= xs[2]
xs[1] &&= xs[3]
try {flag &&= xs[2]} catch(e) {print("bad and")}
try {xs[1] ||= xs[3]} catch(e) {print("bad or")}
print(flag,JSON.stringify(xs))
"#,
        "bad and\nbad or\ntrue [true,false,0,null]\n",
    );
}

#[test]
fn boolean_assignments_check_bounds_and_preserve_rhs_effects_on_error() {
    check_inferred_elf(
        "jx-boolassign-failure",
        r#"const row={ready:true,items:[false],calls:0}
fn fail() {row.calls++;throw "stop"}
try {row.items[1] ||= fail()} catch(e) {print(e,row.calls)}
try {row.ready &&= fail()} catch(e) {print(e,row.ready,row.calls)}
try {row.items[0] ||= fail()} catch(e) {print(e,row.items[0],row.calls)}
"#,
        "index out of bounds 0\nstop true 1\nstop false 2\n",
    );
}

#[test]
fn nullable_i32_narrows_in_then_and_can_return_null() {
    check_inferred_elf(
        "jx-nullable-then",
        r#"fn next(x:?i32):?i32 {
    if x != null {return x+1}
    return null
}
print(next(null),next(0),next(41))
"#,
        "null 1 42\n",
    );
}

#[test]
fn nullable_wide_scalars_narrow_after_early_return() {
    check_inferred_elf(
        "jx-nullable-return",
        r#"fn increment(n:?i64):i64 {
    if n == null {return 0}
    return n+1
}
fn scale(x:?f64):f64 {
    if x == null {return 0.5}
    return x*2.0
}
print(increment(null),increment(4294967296),scale(null),scale(1.25))
"#,
        "0 4294967297 0.5 2.5\n",
    );
}

#[test]
fn nullable_short_circuit_guards_narrow_only_the_selected_operand() {
    check_inferred_elf(
        "jx-nullable-guards",
        r#"fn nonempty(text:?string):bool => text != null && text.length > 0
fn disabled(flag:?bool):bool => flag == null || !flag
print(nonempty(null),nonempty(""),nonempty("ok"))
print(disabled(null),disabled(false),disabled(true))
"#,
        "false false true\ntrue true false\n",
    );
}

#[test]
fn nullable_local_coalesces_without_mutation_then_narrows_after_fill() {
    check_inferred_elf(
        "jx-nullable-fill",
        r#"fn fill(value:?i32) {
    let local:?i32=value
    print(local ?? 7,local == null)
    local ??= 10
    print(local+1)
}
fill(null)
fill(0)
"#,
        "7 true\n11\n0 false\n1\n",
    );
}

#[test]
fn nullable_check_rejects_unguarded_reassigned_and_shadowed_values() {
    let p = Project::new("jx-check-nullable");
    p.write("main.jx", "fn add(x:?i32) {if x != null {print(x+1)}}");
    success(p.jx(&["check", "main.jx"]));
    for source in [
        "fn add(x:?i32) {print(x+1)}",
        "fn add(x:?i32) {print((x ?? null)+1)}",
        "fn add(x:?i32) {if x!=null && x>0 {print(x)};print(x+1)}",
        "fn add(x:?i32):i32 => x",
        "fn add(x:?string) {print(x.length)}",
        "fn add(x:?bool) {if x {print(x)}}",
        "fn add(x:?i32) {let a=x;print(a+1)}",
        "fn add(x:?i32) {if x!=null {if x>0 {x=null};print(x+1)}}",
        "fn next():?i32=>null;print(next()+1)",
        "fn add(x:?i32) {if x != null {x=null;print(x+1)}}",
        "fn add(x:?i32) {if x != null {let x:?i32=null;print(x+1)}}",
    ] {
        p.write("main.jx", source);
        let out = p.jx(&["check", "main.jx"]);
        assert_eq!(out.status.code(), Some(1), "{source}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("null check"),
            "{source}: {out:?}"
        );
    }
}

fn nullable_imports(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "values.jx",
        r#"export fn lookup(found:bool):?i32 {
    if found {return 41}
    return null
}
export const base:?i32=lookup(true)
export fn add(value:i32,extra:?i32):i32 => value+(extra ?? 1)
"#,
    );
    p
}

#[test]
fn nullable_imports_narrow_in_unannotated_callers() {
    let p = nullable_imports("jx-nullable-imports");
    p.write(
        "main.jx",
        r#"import {lookup as read,base as start,add} from "./values"
fn show(found) {
    const value=read(found)
    let other=read(false)
    print(other ?? 7)
    if value==null {return}
    print(add(extra:other,value:value))
}
show(false)
show(true)
if start!=null {print(start+2)}
"#,
    );
    success(p.jx(&["check", "main.jx"]));
    let vm = success(p.jx(&["run", "main.jx"]));
    assert_eq!(vm, "7\n7\n42\n43\n");
    success(compile(&p));
    assert_eq!(success(p.app()), vm);
}

#[test]
fn nullable_imports_reject_unguarded_reads_and_calls() {
    let p = nullable_imports("jx-nullable-import-check");
    for body in [
        "print(read(true)+1)",
        "let value=read(false);print(value+1)",
        "print(start+1)",
        "print(add(read(true),1))",
        "print(add(extra:1,value:read(true)))",
    ] {
        p.write(
            "main.jx",
            &format!("import {{lookup as read,base as start,add}} from './values'\n{body}"),
        );
        failure(p.jx(&["check", "main.jx"]), "null check");
    }
}

fn nullable_relays(name: &str) -> Project {
    let p = nullable_imports(name);
    p.write(
        "relay.jx",
        r#"import {lookup as fetch} from "./values"
export fn forward(found:bool) => pick(found)
export fn filled(found:bool) => forward(found) ?? 7
fn pick(found:bool) {
    if found {return 41}
    const candidate=fetch(found)
    return candidate
}
"#,
    );
    p
}

#[test]
fn nullable_inferred_returns_narrow_across_forward_calls_and_imports() {
    let p = nullable_relays("jx-nullable-relays");
    p.write(
        "main.jx",
        r#"import {forward as read,filled} from "./relay"
fn adjusted(ok:bool) {
    const sample=read(ok)
    if sample==null {return 0}
    return sample+1
}
print(adjusted(false),adjusted(true),filled(false)+1,filled(true)+1)
"#,
    );
    success(p.jx(&["check", "main.jx"]));
    let vm = success(p.jx(&["run", "main.jx"]));
    assert_eq!(vm, "0 42 8 42\n");
    success(compile(&p));
    assert_eq!(success(p.app()), vm);
}

#[test]
fn nullable_inferred_returns_reject_unguarded_imported_results() {
    let p = nullable_relays("jx-nullable-relay-check");
    for body in [
        "print(read(false)+1)",
        "const sample=read(true);print(sample+1)",
        "fn required(ok:bool):i32 => read(ok)",
    ] {
        p.write(
            "main.jx",
            &format!("import {{forward as read}} from './relay'\n{body}"),
        );
        failure(p.jx(&["check", "main.jx"]), "null check");
    }
}

fn check_nullable_results(p: &Project, source: &str, guarded: &str, expected: &str, bad: &[&str]) {
    p.write("main.jx", &format!("{source}{guarded}"));
    success(p.jx(&["check", "main.jx"]));
    let vm = success(p.jx(&["run", "main.jx"]));
    assert_eq!(vm, expected);
    success(compile(p));
    assert_eq!(success(p.app()), vm);
    for expr in bad {
        p.write("main.jx", &format!("{source}print({expr}+1)"));
        let out = p.jx(&["check", "main.jx"]);
        assert!(!out.status.success(), "accepted unguarded {expr}");
        failure(out, "null check");
    }
}

#[test]
fn nullable_callback_results_follow_aliases_factories_and_imports() {
    let p = Project::new("jx-nullable-callbacks");
    p.write(
        "relay.jx",
        r#"interface Read {call(n:i32):?i32}
const read=fn Read(n)=>n>0?n:null
export fn forward(n:i32)=>read(n)
"#,
    );
    let source = r#"import {forward} from "./relay"
interface Read {call(n:i32):?i32}
const read=fn Read(n)=>n>0?n:null
const alias=read
fn make():Read {return fn Read(n)=>n>0?n:null}
const made=make()
fn apply(f:Read,n:i32)=>f(n)
"#;
    check_nullable_results(
        &p,
        source,
        "const value=apply(alias,41)
if value!=null {print(value+1)}
print(read(0) ?? 7,alias.call(1) ?? 8,made(0) ?? 9,forward(2) ?? 0)",
        "42\n7 1 9 2\n",
        &[
            "read(1)",
            "read.call(0)",
            "alias(1)",
            "made(0)",
            "apply(alias,1)",
            "forward(0)",
        ],
    );
}

#[test]
fn nullable_array_elements_follow_aliases_returns_and_imports() {
    let p = nullable_imports("jx-nullable-elements");
    p.write(
        "relay.jx",
        r#"import {lookup} from "./values"
export fn samples(ok:bool)=>[lookup(ok),1]
export fn first(ok:bool)=>samples(ok)[0]
"#,
    );
    let source = r#"import {lookup} from "./values"
import {samples,first} from "./relay"
const xs=[lookup(true),1]
const alias=xs
fn local(n:?i32)=>[n,1]
"#;
    check_nullable_results(
        &p,
        source,
        "const value=alias[0]
if value!=null {print(value+1)}
print(local(0)[0] ?? 7,samples(false)[0] ?? 8,first(true) ?? 9)",
        "42\n0 8 41\n",
        &[
            "[lookup(false),1][0]",
            "xs[0]",
            "alias[0]",
            "local(null)[0]",
            "samples(true)[0]",
            "first(false)",
        ],
    );
}

#[test]
fn nullable_array_writes_follow_aliases_until_rebinding() {
    let p = nullable_imports("jx-nullable-writes");
    p.write(
        "relay.jx",
        r#"import {toU16BE} from "std.bytes"
export fn append(n:?i32) {
    const xs=toU16BE(2)
    const alias=xs
    alias.push(n ?? 8)
    return xs
}
export fn write(xs,n:?i32) {
    const alias=xs
    alias.push(n)
    return xs
}
"#,
    );
    let source = r#"import {lookup} from "./values"
import {append,write} from "./relay"
const seed=1
const xs=[seed,"x"]
const independent=[seed,"y"]
const alias=xs
alias[0]=lookup(true)
let current=[2,"x"]
const old=current
current=[3,"x"]
current[0]=lookup(false)
const saved=append(0)
"#;
    check_nullable_results(
        &p,
        source,
        "const value=xs[0]
if value!=null {print(value+1)}
print(old[0]+1,current.length,current[0] ?? 7,write(saved,0).pop() ?? 8,independent[0]+1)",
        "42\n3 2 7 0 2\n",
        &[
            "xs[0]",
            "alias[0]",
            "current[0]",
            "write(saved,1)[2]",
            "write(saved,1).pop()",
        ],
    );
    p.write(
        "main.jx",
        r#"import {toU16BE} from "std.bytes"
fn bad(n:?i32) {const a=toU16BE(2);const alias=a;alias.push(n)}"#,
    );
    failure(p.jx(&["check", "main.jx"]), "null check");
    for write in ["a[0]=n", "a.push(n)"] {
        p.write(
            "main.jx",
            &format!("fn store(n:?i32) {{const a:i32[]=[1];{write}}}"),
        );
        failure(p.jx(&["check", "main.jx"]), "null check");
    }
}

#[test]
fn nullable_nested_array_reads_follow_inner_aliases_and_imports() {
    let p = nullable_imports("jx-nullable-nested");
    p.write(
        "relay.jx",
        r#"import {lookup} from "./values"
export fn rows(ok:bool)=>[[lookup(ok)]]
export fn first(ok:bool)=>rows(ok)[0][0]
"#,
    );
    let source = r#"import {lookup} from "./values"
import {rows,first} from "./relay"
const grid=[[1,"x"]]
const row=grid[0]
row[0]=lookup(false)
const saved=rows(true)[0]
"#;
    check_nullable_results(
        &p,
        source,
        "const value=saved[0]
if value!=null {print(value+1)}
print(grid.length,grid[0].length,grid[0][0] ?? 7,first(false) ?? 8)",
        "42\n1 2 7 8\n",
        &[
            "grid[0][0]",
            "row[0]",
            "saved[0]",
            "rows(false)[0][0]",
            "first(true)",
        ],
    );
}

#[test]
fn nullable_array_call_writes_follow_named_arguments_and_rebinding() {
    let p = Project::new("jx-nullable-array-call");
    let source = r#"fn store(dst,other,n:?i32):i32 {
    const slot=dst
    slot[0]=n
    return other.length
}
fn detach(dst,n:?i32) {
    dst=[3,"local"]
    dst[0]=n
}
const xs=[1,"x"]
const alias=xs
const other=[2,"y"]
const before=xs[0]
detach(other,41)
const count=store(n:41,other:other,dst:alias)
"#;
    check_nullable_results(
        &p,
        source,
        "const value=xs[0]
if value!=null {print(value+1)}
print(alias[0] ?? 0,other[0]+1,before+1,count+1)",
        "42\n41 3 2 3\n",
        &["xs[0]", "alias[0]"],
    );
}

#[test]
fn nullable_array_call_writes_preserve_typed_element_checks() {
    let p = Project::new("jx-nullable-typed-call");
    let source = "fn save(a,n:?i32){a.push(n)}
fn src():?i32=>null
const a:i32[]=[0]
const alias=a
save(alias,1)
";
    for bad in ["a.push(src())", "alias[0]=src()", "print(a.pop()+1)"] {
        p.write("main.jx", &format!("{source}{bad}"));
        failure(p.jx(&["check", "main.jx"]), "null check");
    }
    p.write("main.jx", &format!("{source}a.push(src() ?? 0)"));
    success(p.jx(&["check", "main.jx"]));
}

#[test]
fn nullable_array_call_writes_follow_deferred_storage_on_scope_exit() {
    let p = Project::new("jx-nullable-call-cleanup");
    let source = r#"fn store(a,n:?i32) {a[0]=n}
fn snapshot() {
    const xs=[3,"x"]
    defer store(xs,null)
    return xs[0]
}
fn shared() {
    const xs=[3,"x"]
    defer store(xs,null)
    return xs
}
fn schedule(a) {defer store(a,null)}
const row=[1,"x"]
let dest=row
{
    defer store(dest,null)
    print(row[0]+1)
    dest=[2,"y"]
}
const other=[1,"z"]
schedule(other)
"#;
    check_nullable_results(
        &p,
        source,
        "print(snapshot()+1,dest[0]+1,row[0] ?? 7,shared()[0] ?? 8,other[0] ?? 9)",
        "2\n4 3 7 8 9\n",
        &["row[0]", "shared()[0]", "other[0]"],
    );
}

#[test]
fn nullable_array_call_writes_reach_nested_aliases_across_imports() {
    let p = nullable_imports("jx-nullable-array-call-import");
    p.write(
        "store.jx",
        r#"import {lookup} from "./values"
export fn store(row,ok:bool) {row[0]=lookup(ok)}
"#,
    );
    p.write(
        "relay.jx",
        r#"import {store as write} from "./store"
export fn relay(grid,ok:bool) {forward(grid[0],ok)}
fn forward(row,ok:bool) {write(row,ok)}
"#,
    );
    let source = r#"import {relay as update} from "./relay"
const grid=[[1,"x"]]
const row=grid[0]
update(grid,false)
"#;
    check_nullable_results(
        &p,
        source,
        "print(grid.length,grid[0].length,row[0] ?? 7,grid[0][0] ?? 8)",
        "1 2 7 8\n",
        &["grid[0][0]", "row[0]"],
    );
}

#[test]
fn nullable_dynamic_writes_use_the_actual_argument_at_each_call() {
    let p = nullable_imports("jx-nullable-dynamic-write");
    let source = r#"import {lookup} from "./values"
fn copy(dst,x) {dst[0]=x}
const risky=[0,"x"]
const alias=risky
const safe=[1,"y"]
const value=lookup(true)
copy(alias,value)
copy(safe,41)
"#;
    check_nullable_results(
        &p,
        source,
        r#"print(safe[0]+1,risky[0] ?? 7)
if value!=null {
    const row=[1,"x"]
    copy(row,value)
    print(row[0]+1)
}"#,
        "42 41\n42\n",
        &["alias[0]", "risky[0]"],
    );
}

#[test]
fn nullable_dynamic_writes_follow_named_arguments_across_untyped_modules() {
    let p = nullable_imports("jx-nullable-dynamic-import");
    p.write("store.jx", "export fn copy(dst,x) {dst[0]=x}");
    p.write(
        "relay.jx",
        r#"import {copy as write} from "./store"
export fn relay(value,grid) {write(x:value,dst:grid[0])}
"#,
    );
    let source = r#"import {lookup} from "./values"
import {relay as update} from "./relay"
const grid=[[1,"x"]]
const row=grid[0]
const safe=[[2,"y"]]
update(grid:grid,value:lookup(false))
update(41,safe)
"#;
    check_nullable_results(
        &p,
        source,
        "print(grid[0].length,row[0] ?? 7,grid[0][0] ?? 8,safe[0][0]+1)",
        "2 7 8 42\n",
        &["row[0]", "grid[0][0]"],
    );
}

#[test]
fn nullable_dynamic_writes_respect_callee_guards_and_track_push() {
    let p = nullable_imports("jx-nullable-dynamic-guards");
    let source = r#"import {lookup} from "./values"
fn guarded(a,x) {if x!=null {a[0]=x}}
fn fill(a,x) {a[0]=x ?? 7}
fn append(a,x) {a.push(x)}
const first=[1,"x"]
const second=[2,"y"]
const xs:i32[]=[0]
guarded(first,lookup(false))
fill(second,lookup(false))
append(xs,lookup(true))
"#;
    check_nullable_results(
        &p,
        source,
        "print(first[0]+1,second[0]+1,xs.pop() ?? 0)",
        "2 8 41\n",
        &["xs.pop()", "xs[0]"],
    );
}

#[test]
fn nullable_rest_writes_only_reach_selected_shared_rows() {
    let p = nullable_imports("jx-nullable-rest-row");
    p.write(
        "store.jx",
        r#"export fn put(x,...rows) {const alias=rows;const second=alias[1];second[0]=x}
export fn safe(x,...rows) {rows[0][0]=x ?? 41}
export fn replace(x,...rows) {rows[0]=x}
"#,
    );
    let source = r#"import {lookup} from "./values"
import {put as write,safe,replace} from "./store"
const a=[1,"a"]
const b=[2,"b"]
const c=[3,"c"]
write(lookup(false),a,b,c)
safe(null,a)
replace(lookup(false),c)
write(40,a,c,b)
"#;
    check_nullable_results(
        &p,
        source,
        "print(a[0]+1,b[0] ?? 7,c[0]+1)",
        "42 7 41\n",
        &["b[0]"],
    );
}

#[test]
fn nullable_rest_writes_follow_spreads_deferred_aliases_and_dynamic_indexes() {
    let p = nullable_imports("jx-nullable-rest-spread");
    let source = r#"import {lookup} from "./values"
fn store(row,x) {row[0]=x}
fn put(x,...rows) {store(rows[0],x)}
fn choose(i:i32,x,...rows) {rows[i][0]=x}
const a=[1,"a"]
const b=[2,"b"]
const c=[3,"c"]
const grid=[[4,"d"]]
const inner=grid[0]
const old=[5,"e"]
let dst=old
{
    defer put(...[null,dst,c])
    print(old[0]+1)
    dst=[6,"f"]
}
put(lookup(false),...grid)
choose(1,null,a,b)
"#;
    check_nullable_results(
        &p,
        source,
        "print(a[0] ?? 7,b[0] ?? 8,c[0]+1,inner[0] ?? 9,old[0] ?? 10,dst[0]+1)",
        "6\n1 8 4 9 10 7\n",
        &["a[0]", "b[0]", "grid[0][0]", "inner[0]", "old[0]"],
    );
}

#[test]
fn nullable_rest_writes_distinguish_slot_replacement_and_saved_children() {
    let p = nullable_imports("jx-nullable-rest-replace");
    let source = r#"import {lookup} from "./values"
fn detached(...rows) {rows[0]=[0,"new"];rows[0][0]=lookup(false)}
fn update(...rows) {const old=rows[0];rows[0]=[1,"new"];old[0]=lookup(false)}
fn write(...rows) {rows[0][0]=lookup(false)}
fn move(...rows) {rows[0]=rows[1];rows[0][0]=lookup(false)}
fn keep(...rows) {rows[0]=rows[0];rows[0][0]=lookup(false)}
fn other(dst,...rows) {rows[0]=dst;rows[1][0]=lookup(false)}
const a=[1,"a"]
const b=[2,"b"]
const c=[3,"c"]
const d=[4,"d"]
const e=[5,"e"]
const f=[6,"f"]
detached(a)
update(b)
write(c)
move(a,d)
keep(e)
other(a,b,f)
"#;
    check_nullable_results(
        &p,
        source,
        "print(a[0]+1,b[0] ?? 7,c[0] ?? 8,d[0] ?? 9,e[0] ?? 10,f[0] ?? 11)",
        "2 7 8 9 10 11\n",
        &["b[0]", "c[0]", "d[0]", "e[0]", "f[0]"],
    );
}

#[test]
fn nullable_rest_writes_forward_replaced_and_original_arguments() {
    let p = nullable_imports("jx-nullable-rest-relay");
    let source = r#"fn put(x,...rows) {rows[1][0]=x}
fn relay(x,...rows) {put(x,...rows)}
fn redirect(x,dst,...rows) {rows[1]=dst;put(x,...rows)}
fn first(row,x) {row[0]=x}
fn forward(...rows) {first(...rows,null)}
const a=[1,"a"]
const b=[2,"b"]
const c=[3,"c"]
const d=[4,"d"]
const e=[5,"e"]
relay(null,a,b)
redirect(null,d,a,c)
forward(e)
"#;
    check_nullable_results(
        &p,
        source,
        "print(a[0]+1,b[0] ?? 7,c[0]+1,d[0] ?? 8,e[0] ?? 9)",
        "2 7 4 8 9\n",
        &["b[0]", "d[0]", "e[0]"],
    );
}

#[test]
fn nullable_rest_sources_select_scalars_across_imports_and_guards() {
    let p = nullable_imports("jx-nullable-tail-scalars");
    p.write(
        "copy.jx",
        r#"export fn copy(dst,...values) {const alias=values;dst[0]=alias[1]}
export fn safe(dst,...values) {dst[0]=values[0] ?? 41}
export fn guarded(dst,...values) {const x=values[0];if x==null {return};dst[0]=x}
"#,
    );
    let source = r#"import {copy as write,safe,guarded} from "./copy"
import {lookup} from "./values"
const a=[1,"a"]
const b=[2,"b"]
const c=[3,"c"]
const d=[4,"d"]
const e=[5,"e"]
write(a,41,null)
write(b,null,41)
write(c,...[0,lookup(false)])
safe(d,null)
guarded(e,null)
"#;
    check_nullable_results(
        &p,
        source,
        "print(a[0] ?? 7,b[0]+1,c[0] ?? 8,d[0]+1,e[0]+1)",
        "7 42 8 42 6\n",
        &["a[0]", "c[0]"],
    );
}

#[test]
fn nullable_rest_sources_share_a_pack_with_destinations() {
    let p = Project::new("jx-nullable-tail-pair");
    let source = r#"fn pair(...xs) {xs[0][0]=xs[1]}
fn relay(...xs) {pair(...xs)}
fn store(dst,x) {dst[0]=x}
fn forward(...xs) {store(...xs)}
fn saved(...xs) {const old=xs[1];xs[1]=41;xs[0][0]=old}
fn reset(...xs) {xs[1]=41;xs[0][0]=xs[1]}
fn shift(dst,...xs) {xs[0]=xs[1];dst[0]=xs[2]}
fn swap(...xs) {xs[1]=xs[2];pair(...xs)}
const a=[1,"a"]
const b=[2,"b"]
const c=[3,"c"]
const d=[4,"d"]
const e=[5,"e"]
const f=[6,"f"]
const g=[7,"g"]
const h=[8,"h"]
pair(a,null)
relay(b,41,null)
relay(c,null,41)
forward(d,null)
saved(e,null)
reset(f,null)
shift(g,1,null,41)
swap(h,1,null)
"#;
    check_nullable_results(
        &p,
        source,
        "print(a[0] ?? 7,b[0]+1,c[0] ?? 8,d[0] ?? 9,e[0] ?? 10,f[0]+1,g[0]+1,h[0] ?? 11)",
        "7 42 8 9 10 42 42 11\n",
        &["a[0]", "c[0]", "d[0]", "e[0]", "h[0]"],
    );
}

#[test]
fn nullable_rest_sources_track_dynamic_positions_and_deferred_scalars() {
    let p = nullable_imports("jx-nullable-tail-defer");
    let source = r#"import {lookup} from "./values"
fn choose(dst,k:i32,...xs) {dst[0]=xs[k]}
fn second(dst,...xs) {dst[0]=xs[1]}
const a=[1,"a"]
const b=[2,"b"]
const c=[3,"c"]
const d=[4,"d"]
const e=[5,"e"]
choose(a,0,41,null)
choose(b,1,40,41)
const gap=JSON.parse("[]")
second(c,...gap,41,null)
const xs=[lookup(false)]
second(d,41,...xs)
let x=lookup(false)
{
    defer second(e,1,x)
    x=41
    print(e[0]+1)
}
"#;
    check_nullable_results(
        &p,
        source,
        "print(a[0] ?? 7,b[0]+1,c[0] ?? 8,d[0] ?? 9,e[0] ?? 10)",
        "6\n41 42 8 9 10\n",
        &["a[0]", "c[0]", "d[0]", "e[0]"],
    );
}

#[test]
fn nullable_spreads_match_literal_elements_and_omitted_defaults() {
    let p = nullable_imports("jx-nullable-spread-elements");
    p.write(
        "store.jx",
        "export fn copy(dst,x=null) {dst[0]=x}\nexport fn put(dst,x) {copy(...[dst,x])}",
    );
    let source = r#"import {lookup} from "./values"
import {copy as write,put} from "./store"
const a=[1,"a"]
const b=[2,"b"]
const c=[3,"c"]
const d=[4,"d"]
const safe=[5,"e"]
write(...[a],...[])
write(...[...[b],lookup(false)])
put(...[],c,...[null])
write(...[d,null])
write(...[safe],...[],lookup(false) ?? 41)
"#;
    check_nullable_results(
        &p,
        source,
        "print(a[0] ?? 1,b[0] ?? 2,c[0] ?? 3,d[0] ?? 4,safe[0]+1)",
        "1 2 3 4 42\n",
        &["a[0]", "b[0]", "c[0]", "d[0]"],
    );
}

#[test]
fn nullable_spreads_bound_dynamic_positions_and_follow_shared_rows() {
    let p = nullable_imports("jx-nullable-spread-positions");
    let source = r#"import {lookup} from "./values"
fn put(dst,x=null) {dst[0]=x}
fn save(dst,x=0,...tail) {dst[0]=x}
const row=[1,"a"]
const grid=[row]
const input=[lookup(false)]
const a=[0,"b"]
const b=[0,"c"]
const safe=[0,"d"]
const fixed:[i32;1]=[41]
const fixedDst=[0,"e"]
const empty:i32[]=[]
put(...grid,lookup(false))
put(a,...empty)
save(b,...input,1)
put(...empty,safe,41)
put(fixedDst,...fixed)
"#;
    check_nullable_results(
        &p,
        source,
        "print(row[0] ?? 1,a[0] ?? 2,b[0] ?? 3,safe[0]+1,fixedDst[0]+1)",
        "1 2 3 42 42\n",
        &["row[0]", "grid[0][0]", "a[0]", "b[0]"],
    );
}

#[test]
fn nullable_spreads_preserve_fresh_lengths_and_forget_resized_aliases() {
    let p = nullable_imports("jx-nullable-spread-length");
    let source = r#"import {lookup} from "./values"
fn write(dst,x=null) {dst[0]=x}
fn shrink(xs:i32[]) {xs.pop()}
const safe=[0,"s"]
const rows=[safe]
write(...rows,41)
const a=[0,"a"]
const b=[0,"b"]
const xs:i32[]=[1]
const alias=xs
shrink(alias)
write(a,...xs)
const readings=[lookup(false)]
const copied=[...readings]
write(b,...copied)
"#;
    check_nullable_results(
        &p,
        source,
        "print(safe[0]+1,a[0] ?? 2,b[0] ?? 3)",
        "42 2 3\n",
        &["a[0]", "b[0]", "copied[0]"],
    );
}

#[test]
fn nullable_spreads_reject_values_bound_to_non_nullable_parameters() {
    let p = nullable_imports("jx-nullable-spread-typed");
    let source = r#"import {lookup} from "./values"
fn take(x:i32):i32=>x
fn pair(x:i32,y:i32):i32=>x+y
const xs=[lookup(false)]
const empty=JSON.parse("[]")
"#;
    check_nullable_results(
        &p,
        source,
        "print(take(...[lookup(false) ?? 41]),pair(...empty,1,2))",
        "41 3\n",
        &[
            "take(...[lookup(true)])",
            "take(...xs)",
            "pair(...empty,lookup(false),2)",
        ],
    );
}

#[test]
fn nullable_spreads_capture_each_value_before_later_mutations_and_cleanup() {
    let p = nullable_imports("jx-nullable-spread-order");
    let source = r#"import {lookup} from "./values"
fn put(dst,x,k=0) {dst[0]=x;return 0}
const a=[41,"a"]
const b=[0,"b"]
const old=[3,"c"]
let dst=old
put(...[b,a[0],put(a,lookup(false))])
{
    defer put(...[dst],...[a[0]])
    print(old[0]+1)
    dst=[4,"d"]
}
"#;
    check_nullable_results(
        &p,
        source,
        "print(a[0] ?? 1,b[0]+1,old[0] ?? 2,dst[0]+1)",
        "4\n1 42 2 5\n",
        &["a[0]", "old[0]"],
    );
}

#[test]
fn nullable_defaults_follow_omissions_and_named_overrides_across_modules() {
    let p = nullable_imports("jx-nullable-defaults");
    p.write(
        "store.jx",
        r#"import {lookup} from "./values"
export fn copy(dst,x=read(),tag="a") {dst[0]=x}
fn read()=>lookup(false)
export fn relay(dst) {copy(dst,tag:"b")}
export fn fill(dst,x=read() ?? 40) {dst[0]=x}
"#,
    );
    let source = r#"import {copy as set,relay,fill} from "./store"
const grid=[[0,"a"]]
const row=grid[0]
const fixed=[0,"b"]
const supplied=[0,"c"]
const safe=[0,"d"]
relay(row)
set(tag:"e",x:41,dst:fixed)
set(supplied,0)
fill(safe)
"#;
    check_nullable_results(
        &p,
        source,
        "print(row[0] ?? 7,fixed[0]+1,supplied[0]+1,safe[0]+1)",
        "7 42 1 41\n",
        &["row[0]", "grid[0][0]"],
    );
}

#[test]
fn nullable_defaults_resolve_earlier_parameters_in_declaration_order() {
    let p = Project::new("jx-nullable-default-chain");
    let source = r#"fn copy(dst,first=null,second=first,last=second) {dst[0]=last}
fn safe(dst,x=null,y=x ?? 40) {dst[0]=y}
const missing=[0,"a"]
const implicit=[0,"b"]
const fixed=[0,"c"]
const guarded=[0,"d"]
copy(missing)
copy(implicit,41,second:null)
copy(fixed,second:41)
safe(guarded)
"#;
    check_nullable_results(
        &p,
        source,
        "print(missing[0] ?? 7,implicit[0] ?? 8,fixed[0]+1,guarded[0]+1)",
        "7 8 42 41\n",
        &["missing[0]", "implicit[0]"],
    );
}

#[test]
fn nullable_defaults_read_shared_arrays_after_argument_evaluation() {
    let p = nullable_imports("jx-nullable-default-read");
    p.write(
        "copy.jx",
        r#"export fn copy(dst,grid,row=grid[0],x=row[0]) {dst[0]=x}
export fn put(a,x) {a[0]=x;return 0}
export fn load(dst,a,k=put(a,null),x=a[0]) {dst[0]=x}
"#,
    );
    let source = r#"import {lookup} from "./values"
import {copy,put,load} from "./copy"
const src=[[lookup(false),"a"]]
const first=[0,"b"]
const second=[0,"c"]
const third=[0,"d"]
const fixed=[0,"e"]
const safe=[0,"f"]
const a=[1,"g"]
const b=[2,"h"]
copy(first,src)
copy(fixed,src,x:41)
load(second,a)
load(third,b,put(b,null))
load(safe,[3,"i"],0)
"#;
    check_nullable_results(
        &p,
        source,
        "print(first[0] ?? 7,second[0] ?? 8,third[0] ?? 9,fixed[0]+1,safe[0]+1)",
        "7 8 9 42 4\n",
        &["first[0]", "second[0]", "third[0]"],
    );
}

#[test]
fn nullable_defaults_apply_writes_only_when_evaluated() {
    let p = Project::new("jx-nullable-default-effects");
    let source = r#"fn put(dst,x) {dst[0]=x;return 0}
fn save(dst,x=null,flag=put(dst,x)) {}
fn write(grid,row=grid[0],x=null) {row[0]=x}
const skipped=[1,"a"]
const later=[2,"b"]
const grid=[[3,"c"]]
const other=[[4,"d"]]
const spare=[5,"e"]
save(skipped,flag:0)
{
    defer save(later)
    print(later[0]+1)
}
write(grid)
write(other,spare)
"#;
    check_nullable_results(
        &p,
        source,
        "print(skipped[0]+1,later[0] ?? 7,grid[0][0] ?? 8,other[0][0]+1,spare[0] ?? 9)",
        "3\n2 7 8 5 9\n",
        &["later[0]", "grid[0][0]", "spare[0]"],
    );
}

#[test]
fn nullable_repl_retains_import_contracts_across_submissions() {
    let p = nullable_imports("jx-nullable-import-session");
    let mut child = Command::new(JX)
        .arg("repl")
        .current_dir(&p.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            br#"import {lookup as read} from "./values"
print(read(true)+1)
fn relay()=>read(true)
print(relay()+1)
import {lookup as other} from "./values"
const value=other(true)
print(value+1)
if value!=null {print(value+1)}
.exit
"#,
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success(), "{err}");
    assert_eq!(out.stdout, b"42\n", "{err}");
    assert_eq!(err.matches("null check").count(), 3, "{err}");
}

#[test]
fn inferred_mixed_arrays_preserve_i32_overflow() {
    check_inferred_elf(
        "jx-mixed-array-overflow",
        r#"const a=[2147483647,1.5,4294967296]
try {print(a[0]+1)} catch(e) {print(e)}
try {print(["s",2147483647+1])} catch(e) {print(e)}
print(a[0],a[1]+1,a[2]+1)
"#,
        "i32 overflow\ni32 overflow\n2147483647 2.5 4294967297\n",
    );
}

#[test]
fn mixed_array_updates_snapshot_before_rhs_and_register_new_layouts() {
    check_inferred_elf(
        "jx-mixed-array-update",
        r#"let n=0
fn index() {n+=1;return 0}
const a=[42,"ok"]
fn change() {a[0]="mutated";return 2}
a[index()]+=change()
a[1]+="!"
print(a,n)
try {a[3]+=change()} catch(e) {print(a,e)}
try {a[1]=a} catch(e) {print(a,e)}
a[0]=[42,21]
a[1]=[]
print(a[0][1],a[1].length)
"#,
        "[44, ok!] 1\n[44, ok!] index out of bounds\n[44, ok!] array assignment would create a cycle\n21 0\n",
    );
}

#[test]
fn mixed_array_literals_still_require_compatible_explicit_types() {
    let p = Project::new("jx-mixed-array-reject");
    for source in [
        "const a:i32[]=[1,\"x\"]\nprint(a)",
        "const a:[i32;2]=[1,\"x\"]\nprint(a)",
        "fn take(a:i32[]){print(a)}\ntake([1,\"x\"])",
        "fn make():i32[]=>[1,\"x\"]\nprint(make())",
    ] {
        failure(p.run(source), "expected an in-range i32 integer");
        failure(
            isolated(&p, &["build", "main.jx", "-o", "app"]),
            "expected i32, got string",
        );
        assert!(!p.0.join("app").exists());
    }
}

#[test]
fn straight_line_scalar_reassignments_do_not_require_a_heap() {
    let p = Project::new("jx-scalar-heap");
    // The Linux x86-64 heap allocator issues mmap via mov eax,9; syscall.
    // Check a managed program too, so a changed encoding can't pass silently.
    let links_allocator = |file: &str| {
        let elf = fs::read(p.0.join(file)).unwrap();
        let mmap = [0xb8, 9, 0, 0, 0, 0x0f, 0x05];
        elf.windows(mmap.len()).any(|bytes| bytes == mmap)
    };
    p.write("managed.jx", "const a=[1,\"x\"]\nprint(a)");
    success(isolated(&p, &["build", "managed.jx", "-o", "managed"]));
    assert!(links_allocator("managed"));
    p.write(
        "main.jx",
        r#"let x=3
print(x)
x=true
print(x)
x=4294967296
print(x)
fn change(n) {
    let local=n+1
    print(n,local)
    n=false
    local=true
    print(n,local)
    n=4294967297
    local=4294967298
    print(n,local)
}
change(7)
"#,
    );
    success(compile(&p));
    assert!(!links_allocator("app"));
    assert_eq!(
        success(p.app()),
        "3\ntrue\n4294967296\n7 8\nfalse true\n4294967297 4294967298\n"
    );
}

#[test]
fn inferred_reassignments_preserve_prior_global_local_and_parameter_values() {
    check_inferred_elf(
        "jx-assign-linear",
        r#"let value=7
const first=value
value="global"
const second=value
value=[3,4]
print(first+1,second.length,value[1])
fn change(arg) {
    const original=arg
    arg="parameter"
    let local=arg
    const saved=local
    local={x:13}
    arg=true
    print(original+1,arg,saved,local.x)
    local=1.5
    return local
}
print(change(41))
print(first,second,value)
"#,
        "8 6 4\n42 true parameter 13\n1.5\n7 global [3, 4]\n",
    );
}

#[test]
fn parallel_reassignment_reads_both_values_before_changing_types() {
    check_inferred_elf(
        "jx-assign-swap",
        r#"let x=1
let y="abc";
[x,y]=[y,x]
print(x,y)
"#,
        "abc 1\n",
    );
}

#[test]
fn lazy_local_tdz_skips_unselected_read_in_shadowing_array_pattern() {
    check_inferred_elf(
        "jx-lazy-local-tdz-shadow",
        r#"const a=17
fn show() {
    let [a]=true ? [55] : [a]
    print(a)
}
show()
print(a)
"#,
        "55\n17\n",
    );
}

#[test]
fn lazy_local_tdz_preserves_effects_until_the_selected_read() {
    check_inferred_elf(
        "jx-lazy-local-tdz-branch",
        r#"const a=17
fn mark(x) {print("mark",x);return x}
fn choose(flag:bool) {
    try {
        let [a]=flag ? [mark(1),a,mark(2)] : [mark(42)]
        print("value",a)
    } catch(e) {print(e)}
    print("outer",a)
}
choose(false)
choose(true)
"#,
        "mark 42\nvalue 42\nouter 17\nmark 1\n\
         cannot access 'a' before initialization\nouter 17\n",
    );
}

#[test]
fn lazy_local_tdz_short_circuits_boolean_conditions() {
    check_inferred_elf(
        "jx-lazy-local-tdz-logic",
        r#"fn check(flag:bool) {
    try {let a=flag ? a : false;print(a)} catch(e) {print(e)}
    try {const b=flag ? true : b;print(b)} catch(e) {print(e)}
}
check(false)
check(true)
"#,
        "false\ncannot access 'b' before initialization\n\
         cannot access 'a' before initialization\ntrue\n",
    );
}

#[test]
fn lazy_local_tdz_never_falls_back_to_a_shadowed_function() {
    check_inferred_elf(
        "jx-lazy-local-tdz-call",
        r#"fn value() {print("outer");return 99}
fn choose(flag:bool) {
    try {
        let value=flag ? value() : 42
        print(value)
    } catch(e) {print(e)}
}
choose(false)
choose(true)
print(value())
"#,
        "42\ncannot access 'value' before initialization\nouter\n99\n",
    );
}

#[test]
fn dynamic_array_pattern_declaration_evaluates_once_and_shares_nested_arrays() {
    check_inferred_elf(
        "jx-dynamic-pattern-decl",
        r#"fn read(value) {print("read");return value}
fn run(flag:bool) {
    const row=[1]
    let source="pending"
    if flag {source=[row,"ok",0]}
    try {
        const [alias,label]=read(source)
        alias[0]=42
        print(row,label)
    } catch(e) {print(e)}
}
run(true)
run(false)
"#,
        "read\n[42] ok\nread\narray destructuring requires an array\n",
    );
}

#[test]
fn dynamic_array_pattern_reads_all_elements_before_overwriting_the_source() {
    check_inferred_elf(
        "jx-dynamic-pattern-assign",
        r#"fn replace(n:i32) {
    let x=[7,"ok"]
    if n==1 {x=[42]}
    if n==2 {x="ab"}
    if n==3 {x=null}
    let y=false
    try {[x,y]=x} catch(e) {print(e)}
    print(x,y)
}
for n in 0..4 {replace(n)}
"#,
        "7 ok\nindex out of bounds\n[42] false\n\
         array destructuring requires an array\nab false\n\
         array destructuring requires an array\nnull false\n",
    );
}

#[test]
fn dynamic_array_pattern_parameter_binds_before_later_defaults() {
    check_inferred_elf(
        "jx-dynamic-pattern-param",
        r#"fn show([a,b],copy=b) {print(a,b,copy)}
fn call(flag:bool) {
    let value=null
    if flag {value=[2,"ok"]}
    try {show(value)} catch(e) {print(e)}
}
call(true)
call(false)
"#,
        "2 ok ok\narray destructuring requires an array\n",
    );
}

#[test]
fn dynamic_array_pattern_loop_checks_each_element_before_entering_the_body() {
    check_inferred_elf(
        "jx-dynamic-pattern-loop",
        r#"try {
    for [a,b],i in [[1,"x"],[true,2],"ab"] {print(i,a,b)}
} catch(e) {print(e)}
"#,
        "0 1 x\n1 true 2\narray destructuring requires an array\n",
    );
}

#[test]
fn dynamic_array_pattern_checks_the_source_even_without_bindings() {
    check_inferred_elf(
        "jx-dynamic-pattern-empty",
        r#"fn empty(flag:bool) {
    let value="ab"
    if flag {value=[1]}
    try {const []=value;print("valid")} catch(e) {print(e)}
}
empty(true)
empty(false)
"#,
        "valid\narray destructuring requires an array\n",
    );
}

#[test]
fn dynamic_array_pattern_rechecks_loop_forward_and_captured_arguments() {
    check_inferred_elf(
        "jx-dynamic-pattern-recheck",
        r#"fn sum([a,b])=>a+b
fn call(pair)=>sum(pair)
fn run() {
    let value=7
    for i in 0..2 {
        try {print(call(value))} catch(e) {print(e)}
        value=[2,3]
    }
}
run()
let shared=0
fn publish() {shared=[4,5]}
publish()
print(call(shared),call([10,11]))
fn delayed() {
    let value=false
    if true {value=make()}
    print(call(value))
}
fn make()=>[20,22]
delayed()
"#,
        "array destructuring requires an array\n5\n9 21\n42\n",
    );
}

#[test]
fn dynamic_array_pattern_rejects_non_arrays_when_no_layout_can_match() {
    check_inferred_elf(
        "jx-dynamic-pattern-noarray",
        r#"fn read(b:bool){
    let x=1
    if b {x="hi"}
    try {const [a]=x;print(a)} catch(e) {print(e)}
}
read(false)
read(true)
try {const [v]=null;print(v)} catch(e) {print(e)}
"#,
        "array destructuring requires an array\narray destructuring requires an array\narray destructuring requires an array\n",
    );
}

#[test]
fn dynamic_array_pattern_keeps_a_still_called_invalid_specialization() {
    let p = Project::new("jx-dynamic-pattern-required");
    let source = r#"fn sum([a,b]):i32=>a+b
let shared=0
fn publish() {shared=[4,5]}
publish()
print(sum(shared))
print(sum(1))
"#;
    let error = "main.jx:1:8: array destructuring requires an array";
    failure(p.run(source), error);
    failure(isolated(&p, &["build", "main.jx", "-o", "app"]), error);
    assert!(!p.0.join("app").exists());
}

#[test]
fn dynamic_array_pattern_errors_point_at_the_pattern_or_first_missing_element() {
    for (source, error) in [
        (
            "const [v]=null;print(v)",
            "main.jx:1:7: array destructuring requires an array",
        ),
        (
            "let src=null\nif true {src=[1]}\nconst [a,b]=src\nprint(a,b)",
            "main.jx:3:10: index out of bounds",
        ),
    ] {
        let p = Project::new("jx-dynamic-pattern-pos");
        failure(p.run(source), error);
        success(isolated(&p, &["build", "main.jx", "-o", "app"]));
        failure(p.app(), error);
    }
}

#[test]
fn nested_pattern_depth_is_checked_for_empty_and_named_leaves() {
    let p = Project::new("jx-pattern-depth");
    for leaf in ["", "x"] {
        let source = |n| format!("let {}{leaf}{} = null", "[".repeat(n), "]".repeat(n));
        p.write("main.jx", &source(64));
        success(p.jx(&["check", "main.jx"]));
        p.write("main.jx", &source(65));
        failure(
            p.jx(&["check", "main.jx"]),
            "pattern nesting limit exceeded",
        );
        failure(compile(&p), "pattern nesting limit exceeded");
        assert!(!p.0.join("app").exists());
    }
}

#[test]
fn nested_pattern_declarations_read_once_and_preserve_references() {
    check_inferred_elf(
        "jx-nested-pattern-declare",
        r#"fn read(value) {print("read");return value}
let [a,[b,c]]=read([1,[2,3]])
print(a,b,c)
const row=[4]
const item={id:5}
const data={user:{name:"Ada"},items:[row,item]}
const {user:{name:n},items:[x,y]}=read(data)
x[0]=42
y.id=6
const {user:{missing}}=data
print(n,row,item.id,missing,data.user)
"#,
        "read\n1 2 3\nread\nAda [42] 6 null {name: Ada}\n",
    );
}

#[test]
fn nested_pattern_parameters_bind_before_later_defaults() {
    check_inferred_elf(
        "jx-nested-pattern-parameter",
        r#"fn copy(value) {print("copy");return value}
fn show([{name:n},[x,y]],label=copy(n),sum=x+y) {print(label,sum)}
show([{name:"Ada"},[2,3]])
show([{name:"Bob"},[6,7]],"override")
try {show([{name:"bad"},[1]])} catch(e) {print(e)}
"#,
        "copy\nAda 5\noverride 13\nindex out of bounds\n",
    );
}

#[test]
fn nested_pattern_loop_checks_each_row_before_entering_the_body() {
    check_inferred_elf(
        "jx-nested-pattern-loop",
        r#"try {
    for {pair:[a,b]},i in [{pair:[1,"x"]},{pair:[true,2]},{pair:"ab"}] {
        print(i,a,b)
    }
} catch(e) {print(e)}
"#,
        "0 1 x\n1 true 2\narray destructuring requires an array\n",
    );
}

#[test]
fn nested_pattern_assignment_finishes_all_reads_before_writing() {
    check_inferred_elf(
        "jx-nested-pattern-assign",
        r#"let value={head:7,pair:[8,9]}
let x=0
let y=0;
({head:value,pair:[x,y]}=value)
print(value,x,y)
try {[value,[x,y]]=[10,[11]]} catch(e) {print(e)}
print(value,x,y)
try {({head:value,pair:[x,y]}={head:12})} catch(e) {print(e)}
print(value,x,y)
"#,
        "7 8 9\nindex out of bounds\n7 8 9\narray destructuring requires an array\n7 8 9\n",
    );
}

#[test]
fn nested_pattern_empty_arrays_are_distinct_from_missing_properties() {
    check_inferred_elf(
        "jx-nested-pattern-fields",
        r#"const row={items:[]}
const {items:[],missing}=row
print(missing,row.items.length)
row.other=[]
try {const {other:[first]}=row;print(first)} catch(e) {print(e)}
try {const {missing:[]}=row} catch(e) {print(e)}
"#,
        "null 0\nindex out of bounds\narray destructuring requires an array\n",
    );
}

#[test]
fn nested_pattern_checks_dynamic_objects_and_empty_children_in_order() {
    check_inferred_elf(
        "jx-nested-pattern-empty",
        r#"fn check(i:i32) {
    let value={length:42}
    if i==1 {value="ab"}
    if i==2 {value=[1,2]}
    try {const {length}=value;print(length)} catch(e) {print(e)}
    try {const [{}]=[value];print("object")} catch(e) {print(e)}
    try {const {data:[]}={data:value};print("array")} catch(e) {print(e)}
}
for i in 0..3 {check(i)}
try {const [{},last]=["bad"];print(last)} catch(e) {print(e)}
"#,
        concat!(
            "42\nobject\narray destructuring requires an array\n",
            "object destructuring requires an object or struct\n",
            "object destructuring requires an object or struct\n",
            "array destructuring requires an array\n",
            "object destructuring requires an object or struct\n",
            "object destructuring requires an object or struct\n",
            "array\nobject destructuring requires an object or struct\n",
        ),
    );
}

#[test]
fn pattern_options_evaluate_defaults_once_only_for_missing_values() {
    check_inferred_elf(
        "jx-pattern-options-lazy",
        r#"fn mark(n) {print("default",n);return n}
fn show(row,obj) {
    const [first=mark(2)+1,...tail]=row
    const {old:x=mark(7),...rest}=obj
    print(first,x,JSON.stringify(tail),JSON.stringify(rest))
}
show([null],{old:null})
show([false,1],{old:0,a:2})
show([],{})
"#,
        "null null [] {}\nfalse 0 [1] {\"a\":2}\ndefault 2\ndefault 7\n3 7 [] {}\n",
    );
}

#[test]
fn pattern_options_array_rest_copies_slots_and_shares_nested_values() {
    check_inferred_elf(
        "jx-pattern-options-array",
        r#"const source=[1,2,[3]]
const [head=0,...tail]=source
tail[0]=20
tail[1][0]=30
try {tail.push(0)} catch(e) {print(e)}
try {tail.pop()} catch(e) {print(e)}
print(head,JSON.stringify(source),JSON.stringify(tail))
"#,
        "method 'push' requires a dynamic array (T[])\nmethod 'pop' requires a dynamic array (T[])\n1 [1,2,[30]] [20,[30]]\n",
    );
}

#[test]
fn pattern_options_object_rest_excludes_source_keys_and_preserves_order() {
    check_inferred_elf(
        "jx-pattern-options-object",
        r#"const source={z:{n:1},old:2,x:3}
source.a=null
const {old:x=7,...rest}=source
rest.x=30
rest.z.n=10
print(x,JSON.stringify(source),JSON.stringify(rest))
"#,
        "2 {\"z\":{\"n\":10},\"old\":2,\"x\":3,\"a\":null} {\"z\":{\"n\":10},\"x\":30,\"a\":null}\n",
    );
}

#[test]
fn pattern_options_nested_parameters_bind_before_later_defaults() {
    check_inferred_elf(
        "jx-pattern-options-parameters",
        r#"fn show({items:[x=1,...tail],...rest},copy=x) {
    print(copy,JSON.stringify(tail),JSON.stringify(rest))
}
show({items:[]})
show({items:[null,2],tag:true})
"#,
        "1 [] {}\nnull [2] {\"tag\":true}\n",
    );
}

#[test]
fn pattern_options_parameter_defaults_observe_declaration_order() {
    check_inferred_elf(
        "jx-pattern-options-shadow",
        r#"const y=8
fn show({x=y,y=1},[a=x,b=a+1]) {print(x,y,a,b)}
show({x:3},[])
try {show({},[])} catch(e) {print(e)}
print(y)
"#,
        "3 1 3 4\ncannot access 'y' before initialization\n8\n",
    );
}

#[test]
fn pattern_options_loop_checks_each_row_for_missing_keys_and_items() {
    check_inferred_elf(
        "jx-pattern-options-loop",
        r#"for [{old:x=7,...rest},y=1,...tail],i in [[{old:null},null,3],[{a:2}],[{old:4},5]] {
    print(i,x,y,JSON.stringify(rest),JSON.stringify(tail))
}
"#,
        "0 null null {} [3]\n1 7 1 {\"a\":2} []\n2 4 5 {} []\n",
    );
}

#[test]
fn pattern_options_assignment_commits_only_after_all_reads_and_defaults_succeed() {
    check_inferred_elf(
        "jx-pattern-options-assignment",
        r#"fn fail() {throw "failed"}
let x={a:1}
let rest={}
let y=0;
({old:x=7,...rest}=x)
print(x,JSON.stringify(rest),y)
try {[x,{...rest},y=fail()]=[8,{b:2}]} catch(e) {print(e)}
print(x,JSON.stringify(rest),y)
try {[x,y,...rest]=[9]} catch(e) {print(e)}
print(x,JSON.stringify(rest),y)
"#,
        "7 {\"a\":1} 0\nfailed\n7 {\"a\":1} 0\nindex out of bounds\n7 {\"a\":1} 0\n",
    );
}

#[test]
fn module_reassignment_is_visible_to_other_functions_without_changing_snapshots() {
    check_inferred_elf(
        "jx-assign-captured",
        r#"let z=1
fn set() {z="ok"}
fn get()=>z
const old=get()
set()
print(old,z,get())
"#,
        "1 ok ok\n",
    );
}

#[test]
fn long_assignment_chain_keeps_the_last_value_on_an_untaken_type_change() {
    use std::fmt::Write as _;

    let mut source = String::from("fn f(flag:bool){\nlet x=0\n");
    for value in 1..=3200 {
        writeln!(source, "x={value}").unwrap();
    }
    source.push_str("if flag {x=\"end\"}\nprint(x)\n}\nf(true)\nf(false)\n");
    check_inferred_elf("jx-assign-chain", &source, "end\n3200\n");
}

#[test]
fn inferred_assignments_follow_branches_shadowing_and_loop_backedges() {
    check_inferred_elf(
        "jx-assign-flow",
        r#"fn pick(flag:bool) {
    let x=8
    if flag {x="yes"} else {x=4294967296}
    const saved=x
    {let x=false;x="inner";print(x)}
    if flag {x=false}
    print(saved,x)
}
pick(true)
pick(false)
fn cycle(n:i32) {
    let x=5
    for i in 0..n {
        const old=x
        if i==0 {x="one"} else {x=false}
        print(i,old,x)
    }
    print("end",x)
}
cycle(0)
cycle(2)
"#,
        "inner\nyes false\ninner\n4294967296 4294967296\nend 5\n0 5 one\n1 one false\nend false\n",
    );
}

#[test]
fn inferred_assignments_commit_only_after_the_selected_expression_succeeds() {
    check_inferred_elf(
        "jx-assign-fault",
        r#"fn fail() {print("rhs");throw "failed"}
fn replace(flag:bool) {
    let x=42
    try {x=flag ? "ok" : fail()} catch(e) {print("caught",e,x)}
    print("after",x)
    try {x=2147483647+1} catch(e) {print(e,x)}
    print("final",x)
}
replace(true)
replace(false)
"#,
        "after ok\ni32 overflow ok\nfinal ok\nrhs\ncaught failed 42\nafter 42\ni32 overflow 42\nfinal 42\n",
    );
}

#[test]
fn reassignment_preserves_explicit_types_and_const_restrictions() {
    let p = Project::new("jx-assign-reject");
    for (source, vm_error, build_error) in [
        (
            "let x:i32=4\nx=\"bad\"\nprint(x)",
            "expected an in-range i32 integer",
            "expected i32, got string",
        ),
        (
            "fn f(x:i32){x=\"bad\";print(x)}\nf(1)",
            "expected an in-range i32 integer",
            "expected i32, got string",
        ),
        (
            "const x=4\nx=\"bad\"\nprint(x)",
            "cannot assign to const 'x'",
            "cannot assign to const 'x'",
        ),
    ] {
        failure(p.run(source), vm_error);
        failure(
            isolated(&p, &["build", "main.jx", "-o", "app"]),
            build_error,
        );
        assert!(!p.0.join("app").exists());
    }
}

#[test]
fn switch_uses_strict_values_lazy_labels_and_loop_continue() {
    let p = Project::new("jx-switch");
    p.write(
        "main.jx",
        r#"
        fn tag(n:i32):i32 {
            switch (n) {
                case 0: return 10
                default: return -1
                case 1: return 20
                case 2: return 30
            }
        }
        fn count():i32 {
            let s=0
            for i in 0..5 {
                switch (i) {
                    case 0: continue
                    case 1: s+=2
                    case 2: s+=3; break
                    default: s+=10
                }
                s++
            }
            return s
        }
        print(tag(0), tag(1), tag(2), tag(3), count())
        switch (true) {case 1: print(99); break; case !false: print(7); break; case 1%0: print(8)}
        print(~0, true == !false, 1 != true, false ? 1%0 : 2*3)
    "#,
    );
    compare(&p, b"10 20 30 -1 32\n7\n-1 true true 6\n");
    assert!(String::from_utf8_lossy(&jit(&p).stderr).contains("compiled=2 calls=5"));
}

#[test]
fn module_diamond_links_specializations_and_interns_unicode_once() {
    let p = Project::new("jx-graph");
    p.write("common.jx", "print(\"init\")\nexport fn id(value) => value\nexport fn choose(b:bool):string => b ? \"甲🙂\" : \"\"");
    p.write("a.jx", "import {id as same} from './common'\nfn local(n:i32):i32 => n+1\nexport fn a() => same(local(40))\nprint(a())");
    p.write("b.jx", "import {id,choose} from './common'\nfn local():string => choose(true)\nexport fn b() => id(local())\nprint(b())");
    p.write(
        "main.jx",
        r#"
        import {a as first} from "./a"
        import {b} from "./b"
        import {choose} from "./common"
        const value=b()
        print(first(),value.length,value=="甲🙂",value!=choose(false),"",-2147483648)
        switch (value) {case "甲🙂": print(true); break; default: print(false)}
    "#,
    );
    compare(
        &p,
        "init\n41\n甲🙂\n41 2 true true  -2147483648\ntrue\n".as_bytes(),
    );
}

#[test]
fn dependency_fault_keeps_origin_after_relocation_and_stops_initializers() {
    let p = Project::new("jx-graph-error");
    p.write("dep.jx", "export fn fail(n:i32):i32 => 42 % n\nprint(8)");
    p.write("caller.jx", "import {fail} from './dep'\nprint(1,fail(0))");
    p.write("main.jx", "import {} from './caller'\nprint(99)");
    let vm = p.jx(&["run", "main.jx"]);
    assert_eq!(vm.stdout, b"8\n", "{vm:?}");
    failure(vm.clone(), "dep.jx:1:33: remainder by zero");
    success(compile(&p));
    let out = p.app();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, vm.stdout);
    assert_eq!(out.stderr, vm.stderr);
    success(isolated(
        &p,
        &[
            "--diagnostic=json",
            "build",
            "main.jx",
            "--backend=jx",
            "-o",
            "other",
        ],
    ));
    for path in ["main.jx", "caller.jx", "dep.jx"] {
        fs::remove_file(p.0.join(path)).unwrap();
    }
    fs::rename(p.0.join("other"), p.0.join("moved")).unwrap();
    let out = Command::new(p.0.join("moved"))
        .env_clear()
        .output()
        .unwrap();
    assert_eq!(out.stdout, b"8\n");
    failure(out, r#"/dep.jx","line":1,"column":33,"code":"JX1002""#);
}

#[test]
fn array_growth_keeps_aliases_and_evaluates_each_update_once() {
    let p = Project::new("jx-array-growth");
    p.write(
        "main.jx",
        r#"
        fn add(a:i32[], n:i32):i32 => a.push(n)
        fn pick(a:i32[], b:i32[], flag:bool):i32[] => flag ? a : b
        const a:i32[]=[7]
        const b:i32[]=[]
        const alias=pick(a,b,true)
        for i in 0..1023 { add(alias,i) }
        a[0]+=alias.push(42)
        for i in 0..8192 { alias.push(i) }
        print(a==alias,a!=b,a.length,a[0],a[1024],alias.pop(),a.length)
        print(add(b,-1),b.pop(),b.length)
    "#,
    );
    compare(&p, b"true true 9217 1032 42 8191 9216\n1 -1 0\n");
}

#[test]
fn nested_rows_preserve_layout_aliases_and_separators() {
    let p = Project::new("jx-row-layouts");
    p.write(
        "main.jx",
        r#"
        struct Bag { rows:i32[][], flags:bool[] }
        let row:i32[]=[1]
        let fixed:[i32[];2]=[row,row]
        let rows:i32[][]=true ? [row,[]] : []
        let pairs:[i32;2][]=[[3,4]]
        let grid=[[5,6],[7,8]]
        let bag=Bag{rows:rows,flags:[true,false]}
        print(fixed,rows,pairs,grid,bag)
        row.push(2)
        fixed[1]=[9]
        pairs.push([10,11])
        rows=false ? [] : [[],row]
        print(fixed,rows,pairs,bag,[false,true])
    "#,
    );
    assert_eq!(
        success(p.backends()),
        concat!(
            "[[1], [1]] [[1], []] [[3, 4]] [[5, 6], [7, 8]] Bag {rows: [[1], []], flags: [true, false]}\n",
            "[[1, 2], [9]] [[], [1, 2]] [[3, 4], [10, 11]] Bag {rows: [[1, 2], []], flags: [true, false]} [false, true]\n"
        )
    );
}

#[test]
fn array_faults_match_reference_before_and_after_rhs_mutation() {
    for (i, (statement, reason)) in [
        ("print(99,a[-1])", "index out of bounds"),
        ("const b=[0]; print(b[-1])", "index out of bounds"),
        ("const b=[0]; b[1]++", "index out of bounds"),
        ("a[1] = 1 % 0", "remainder by zero"),
        ("a[1] += 1 % 0", "index out of bounds"),
        ("a[0] += a.pop()", "index out of bounds"),
        ("print(a.pop(),a.pop())", "cannot pop an empty array"),
        ("print(false == (1%0))", "remainder by zero"),
    ]
    .into_iter()
    .enumerate()
    {
        let p = Project::new(&format!("jx-array-fault-{i}"));
        let vm = p.run(&format!("const a:i32[]=[3]\nprint(7)\n{statement}"));
        assert_eq!(vm.stdout, b"7\n", "{vm:?}");
        let err = vm.stderr.clone();
        failure(vm, reason);
        success(compile(&p));
        let out = p.app();
        assert_eq!(out.stdout, b"7\n");
        assert_eq!(out.stderr, err, "{statement}");
        assert_eq!(out.status.code(), Some(1));
    }
}

#[test]
fn fixed_arrays_are_local_to_each_iteration_and_recursive_frame() {
    let p = Project::new("jx-fixed-reentry");
    p.write(
        "main.jx",
        r#"
        fn walk(n:i32):i32 {
            const v:[i32;2]=[n,1]
            const a=v
            if n==0 {return 0}
            const s=walk(n-1)
            a[1]+=v[0]
            return s+v[1]
        }
        fn total(n:i32):i32 {
            let s=0
            for i in 0..n {
                const a=[i,2,3]
                const b=[i,2,3]
                const alias = i%2 == 0 ? a : b
                alias[0]++
                if a!=b {s+=a[0]+b[0]+alias.length}
            }
            return s
        }
        print(walk(100), total(10))
    "#,
    );
    compare(&p, b"5150 130\n");
    assert_eq!(jit(&p).stderr, b"jit: compiled=2 calls=2\n");
}

#[test]
fn jit_frame_capacity_counts_array_words_and_reuses_float_temporaries() {
    let p = Project::new("jit-frame-budget");
    // One 4-byte parameter plus 255 elements exactly fills the frame.
    // The index is an immediate. Its result can replace the dead parameter.
    for count in [255, 256, 257] {
        let values = vec!["x"; count].join(",");
        let source = format!(
            "fn f(x:i32):i32 {{const a=[{values}]; return a[{}]}}\nprint(f(12),f(-2),f(33))",
            count - 1
        );
        assert_eq!(success(p.run(&source)), "12 -2 33\n");
        for flag in ["--jit", "--jit-hot=2"] {
            let out = isolated(&p, &["run", "main.jx", flag, "--jit-stats"]);
            assert!(out.status.success(), "{out:?}");
            assert_eq!(out.stdout, b"12 -2 33\n");
            let stats = match (count == 255, flag) {
                (true, "--jit") => "compiled=1 calls=3",
                (false, "--jit") => "compiled=0 calls=0",
                (true, _) => "compiled=1 calls=2 cold=1 declined=0 bytes=4096",
                (false, _) => "compiled=0 calls=0 cold=1 declined=1 bytes=0",
            };
            assert_eq!(out.stderr, format!("jit: {stats}\n").as_bytes());
        }
    }
    let chain = "x=x+0.25;".repeat(95);
    let source = format!("fn f(x:f64):f64 {{{chain}return x}}\nprint(f(1.5),f(9.0),f(0.25))");
    let vm = success(p.run(&source));
    assert_eq!(vm, "25.25 32.75 24\n");
    let out = jit(&p);
    assert!(out.status.success());
    assert_eq!(out.stdout, vm.as_bytes());
    assert_eq!(out.stderr, b"jit: compiled=1 calls=3\n");
}

#[test]
fn jit_inline_arrays_survive_recursive_calls_and_nested_loop_backedges() {
    let p = Project::new("jx-jit-inline-recursion");
    // The first call stays cold in hot mode. Later calls must reuse code
    // without sharing arrays or the live f64 across recursive frames.
    let vm = success(p.run(
        r#"
        fn walk(n:i32):f64 {
            const offset=n+0.5
            const a=[n,2,3]
            const b=[10,20,30]
            const alias=n%2==0 ? a : b
            let sum=0.0
            if n>0 {sum=walk(n-1)}
            for i in 0..2 {
                const row=[i,1,2]
                for j in 0..3 {
                    alias[j]+=row[(i+j)%3]
                }
            }
            return sum + a[n%3] + b[2-n%3] + alias[1] + offset
        }
        print(walk(0), walk(3), walk(1))
    "#,
    ));
    assert_eq!(vm, "36.5 172 86\n");
    for (flag, stats) in [
        ("--jit", "compiled=1 calls=3"),
        (
            "--jit-hot=2",
            "compiled=1 calls=2 cold=1 declined=0 bytes=4096",
        ),
    ] {
        let out = isolated(&p, &["run", "main.jx", flag, "--jit-stats"]);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, vm.as_bytes());
        assert_eq!(out.stderr, format!("jit: {stats}\n").as_bytes());
    }
}

#[test]
fn jit_inline_bounds_errors_match_vm_beside_cross_frame_fallback() {
    let p = Project::new("jx-jit-inline-bounds");
    // Only local can run as machine code. borrowed must still see bump's
    // write through the array parameter, even after local becomes hot.
    let vm = p.run(
        r#"
        fn bump(a:[i32;2]):i32 {a[0]++; return a[1]}
        fn borrowed(x:i32):i32 {
            const a=[x,10]
            return bump(a)+a[0]
        }
        fn local(i:i32):i32 {
            const a=[7,9]
            const b=a
            b[i]+=1
            return a[i]
        }
        print(borrowed(2),local(1),local(0),borrowed(3),local(1))
        print(local(-1))
    "#,
    );
    assert_eq!(vm.stdout, b"13 10 8 14 10\n");
    failure(vm.clone(), "index out of bounds");
    for (flag, stats) in [
        ("--jit", "compiled=1 calls=4"),
        (
            "--jit-hot=2",
            "compiled=1 calls=3 cold=1 declined=0 bytes=4096",
        ),
    ] {
        let out = isolated(&p, &["run", "main.jx", flag, "--jit-stats"]);
        assert_eq!(out.status, vm.status);
        assert_eq!(out.stdout, vm.stdout);
        assert_eq!(
            out.stderr
                .strip_prefix(format!("jit: {stats}\n").as_bytes()),
            Some(vm.stderr.as_slice()),
            "{out:?}"
        );
    }
}

#[test]
fn scalar_leaf_imported_fault_runs_caller_cleanup_once() {
    let p = Project::new("jx-leaf-module");
    p.write("child.jx", "export fn bump(x:i32):i32 => x + 1");
    let vm = p.run(
        r#"
        import {bump} from './child'
        fn run(x:i32):i32 {
            defer print(9)
            errdefer print(8)
            return 2+bump(x)
        }
        print(run(3))
        print(run(2147483647))
    "#,
    );
    assert_eq!(vm.status.code(), Some(1));
    assert_eq!(vm.stdout, b"9\n6\n8\n9\n");
    assert!(vm.stderr.ends_with(b"child.jx:1:32: i32 overflow\n"));
    success(compile(&p));
    let app = p.app();
    assert_eq!(app.status, vm.status);
    assert_eq!(app.stdout, vm.stdout);
    assert_eq!(app.stderr, vm.stderr);
}

fn scalar_leaf_fault(
    name: &str,
    source: &str,
    stdout: &[u8],
    diagnostic: &str,
    eager: &str,
    hot: &str,
) {
    let p = Project::new(name);
    let vm = p.run(source);
    assert_eq!(vm.status.code(), Some(1));
    assert_eq!(vm.stdout, stdout);
    assert_eq!(vm.stderr, format!("main.jx:{diagnostic}\n").as_bytes());
    for (flag, stats) in [("--jit", eager), ("--jit-hot=2", hot)] {
        let out = isolated(&p, &["run", "main.jx", flag, "--jit-stats"]);
        assert_eq!(out.status, vm.status);
        assert_eq!(out.stdout, vm.stdout);
        assert_eq!(
            out.stderr
                .strip_prefix(format!("jit: {stats}\n").as_bytes()),
            Some(vm.stderr.as_slice()),
            "{out:?}"
        );
    }
    success(compile(&p));
    let app = p.app();
    assert_eq!(app.status, vm.status);
    assert_eq!(app.stdout, vm.stdout);
    assert_eq!(app.stderr, vm.stderr);
}

#[test]
fn scalar_leaf_depth_precedes_body_overflow_at_the_last_frame() {
    // The first leaf occupies frame 1024. The next call must fail at
    // the call site before the overflowing addition can run.
    scalar_leaf_fault(
        "jx-leaf-depth",
        r#"fn plus(x:i32):i32 => x+1
fn walk(n:i32,x:i32):i32 => n==0 ? 1+plus(x) : 1+walk(n-1,x)
print(walk(1022,7))
print(walk(1023,2147483647))"#,
        b"1031\n",
        "2:38: call depth exceeded",
        "compiled=2 calls=2",
        "compiled=1 calls=2 cold=1 declined=0 bytes=4096",
    );
}

#[test]
fn scalar_leaf_arguments_run_once_in_order_and_errors_keep_the_body_position() {
    // The first argument is used twice. Both arguments must finish before
    // the first addition fails, even after outer becomes hot.
    scalar_leaf_fault(
        "jx-leaf-arguments",
        r#"fn mark(x:i32):i32 { print(x);return x }
fn twice(x:i32,y:i32):i32 => x+x+y
fn outer(x:i32,y:i32):i32 => 1+twice(x,y)
print(1+twice(mark(3),mark(1)))
print(outer(5,2))
print(outer(mark(1073741824),mark(2)))"#,
        b"3\n1\n8\n13\n1073741824\n2\n",
        "2:31: i32 overflow",
        "compiled=2 calls=3",
        "compiled=2 calls=2 cold=2 declined=0 bytes=8192",
    );
}

#[test]
fn scalar_leaf_power_of_two_remainders_keep_sign_and_minus_one_overflow() {
    scalar_leaf_fault(
        "jx-leaf-remainder",
        r#"fn mix(x:i32):i32 => x%1 + x%2 + x%8 + x%256 + x%-8 + x%1073741824
fn wrap(x:i32):i32 => 1+mix(x)
print(wrap(-2147483648),wrap(-2147483647),wrap(-257),wrap(-8),wrap(-1),wrap(0),wrap(7),wrap(2147483647))
fn neg(x:i32):i32 => x%-1
print(neg(5))
print(neg(-2147483648))"#,
        b"1 -1073742092 -260 -15 -4 1 30 1073742094\n0\n",
        "4:23: i32 overflow",
        "compiled=3 calls=10",
        "compiled=2 calls=8 cold=3 declined=0 bytes=8192",
    );
}

#[test]
fn three_hot_integers_survive_float_return_and_failure() {
    let p = Project::new("jx-call-spills");
    // Give all three incoming integers enough uses to occupy R9D..R11D.
    // The leaf writes these same registers, then returns through RDX.
    let vm = p.run(
        r#"
        fn ratio(a:i32,b:i32,c:i32,d:i32):f64 => a+b+c%d+0.5
        fn keep(x:i32,y:i32,z:i32,d:i32):f64 {
            const r=ratio(4,5,6,d)
            return r+x+y+z+x+y+z+x+y+z+x+y+z+x+y+z+x+y+z+x+y+z+x+y+z
        }
        print(keep(1,2,3,7),keep(2,-1,0,2))
        print(keep(1,2,3,0))
    "#,
    );
    assert_eq!(vm.stdout, b"63.5 17.5\n");
    failure(vm.clone(), "remainder by zero");
    let out = isolated(&p, &["run", "main.jx", "--jit", "--jit-stats"]);
    assert_eq!(out.status, vm.status);
    assert_eq!(out.stdout, vm.stdout);
    assert_eq!(
        out.stderr.strip_prefix(b"jit: compiled=2 calls=3\n"),
        Some(vm.stderr.as_slice()),
        "{out:?}"
    );
    success(compile(&p));
    let app = p.app();
    assert_eq!(app.status, vm.status);
    assert_eq!(app.stdout, vm.stdout);
    assert_eq!(app.stderr, vm.stderr);
}

#[test]
fn live_scalars_survive_calls_on_loop_backedges_and_recursive_errors() {
    let p = Project::new("jx-call-live");
    // The first walk warms both entries. The final call faults in mix
    // after descending through several independently updated frames.
    let vm = p.run(
        r#"
        fn mix(a:i32,b:i32,c:i32,d:i32):i32 => (a+2*b+3*c)%d
        fn walk(n:i32,seed:i32,add:bool,divisor:i32):i32 {
            if n==0 {return mix(seed,n,1,divisor)}
            let x=seed+n
            let y=seed-n
            for i in 0..3 {
                x+=mix(y,n,i,17)
                y+=mix(x,i,n,23)
                if add {x+=y} else {y-=x}
            }
            const child=walk(n-1,seed+1,!add,divisor)
            return child+x+2*y+(add ? n : -n)
        }
        print(walk(0,3,true,5),walk(3,2,true,7),walk(4,5,false,11))
        print(walk(4,2,true,0))
    "#,
    );
    assert_eq!(vm.stdout, b"1 389 356\n", "{vm:?}");
    failure(vm.clone(), "remainder by zero");
    for (flag, stats) in [
        ("--jit", "compiled=2 calls=4"),
        (
            "--jit-hot=2",
            "compiled=1 calls=3 cold=2 declined=0 bytes=4096",
        ),
    ] {
        let out = isolated(&p, &["run", "main.jx", flag, "--jit-stats"]);
        assert_eq!(out.status, vm.status);
        assert_eq!(out.stdout, vm.stdout);
        assert_eq!(
            out.stderr
                .strip_prefix(format!("jit: {stats}\n").as_bytes()),
            Some(vm.stderr.as_slice()),
            "{out:?}"
        );
    }
    success(compile(&p));
    let app = p.app();
    assert_eq!(app.status, vm.status);
    assert_eq!(app.stdout, vm.stdout);
    assert_eq!(app.stderr, vm.stderr);
}

#[test]
fn live_scalars_survive_wide_calls_and_tail_argument_permutations() {
    let p = Project::new("jx-call-wide");
    // Swap the fifth and sixth arguments and both doubles before a
    // tail transfer to another function using the same argument area.
    let vm = success(p.run(
        r#"
        fn finish(n:i32,a:i32,b:i32,c:i32,e:i32,d:i32,y:f64,x:f64):f64 {
            if n+a+2*b+3*c+4*d+5*e==55 {return x}
            return y
        }
        fn rotate(n:i32,a:i32,b:i32,c:i32,d:i32,e:i32,x:f64,y:f64):f64 {
            if n>0 {return rotate(n-1,b,c,a,e,d,y,x)}
            return finish(n,a,b,c,e,d,y,x)
        }
        fn run(k:i32,x:f64,y:f64):i32 {
            const a=k+1
            const b=k+2
            const c=k+3
            const left=rotate(6,k,a,b,c,k+4,x,y)
            const right=rotate(3,k,a,b,k+4,c,x,y)
            if 1/left<0 {
                if right>1.0 {return k+2*a+3*b+4*c}
                return -2
            }
            return -1
        }
        print(run(1,-0.0,1.0000000000000002),run(1,0.0,1.0),run(1,-0.0,1.0))
    "#,
    ));
    assert_eq!(vm, "30 -1 -2\n");
    success(compile(&p));
    assert_eq!(success(p.app()), vm);
}

#[test]
fn float_call_graph_preserves_payloads_and_unordered_comparisons() {
    let p = Project::new("jx-float");
    let src = r#"
        fn calc(x:f64,n:i32,z:f64,y:f64):f64 => (x+n)*z/y
        fn sum(n:i32,x:f64):f64 => n==0 ? -x : calc(x,n,0.125,2.5)+sum(n-1,x)
        fn flags(x:f64,y:f64):i32 {
            let r=0
            if x==y {r+=1}
            if x!=y {r+=2}
            if x<y {r+=4}
            if x>y {r+=8}
            if x<=y {r+=16}
            if x>=y {r+=32}
            return r
        }
        fn ratio(x:i32,y:i32):f64 => x/y
        fn reverse(x:f64):f64 => -x
        fn swap(n:i32,a:f64,b:f64):f64 => n==0 ? a : swap(n-1,b,a)
        print(calc(-2.5,5,-3.5,2.0)==-4.375,sum(20,2.5)>10,ratio(1,0)>2147483647,ratio(0,0)!=0)
        print(flags(0.0,0.0),flags(0.0,1.0),flags(1.0,0.0),flags(0/0,0.0),flags(0,0/0))
        print(1/reverse(0.0)<0,swap(100001,1.0,2.0)==2,ratio(-2147483648,-1)>2147483647)
    "#;
    let vm = p.run(src);
    assert_eq!(
        vm.stdout, b"true true true true\n49 22 42 2 2\ntrue true true\n",
        "{vm:?}"
    );
    let immediate = jit(&p);
    assert_eq!(immediate.stdout, vm.stdout);
    assert_eq!(immediate.stderr, b"jit: compiled=6 calls=12\n");
    let hot = isolated(&p, &["run", "main.jx", "--jit-hot=2", "--jit-stats"]);
    assert_eq!(hot.stdout, vm.stdout);
    assert!(hot.stderr.starts_with(b"jit: compiled=5 calls="), "{hot:?}");
    success(compile(&p));
    assert_eq!(success(p.app()).as_bytes(), vm.stdout);
    // The full f64 payload crosses the VM boundary, not just a boolean test.
    p.write(
        "main.jx",
        &format!("{src}\nprint(sum(20,2.5),ratio(1,0),ratio(0,0))"),
    );
    let vm = p.jx(&["run", "main.jx"]);
    let native = jit(&p);
    assert!(vm.stdout.ends_with(b"10.499999999999998 Infinity NaN\n"));
    assert_eq!(native.stdout, vm.stdout);
    assert_eq!(native.stderr, b"jit: compiled=6 calls=15\n");
    fs::remove_file(p.0.join("app")).unwrap();
    success(compile(&p));
    assert_eq!(success(p.app()).as_bytes(), vm.stdout);
}

#[test]
fn float_print_preserves_shortest_decimals_and_deferred_values() {
    let p = Project::new("jx-float-print");
    let vm = success(p.run(
        r#"fn show(x:f64):i32 {
    defer print("captured",x,1/x)
    print(7,true,x,1.25,0.1+0.2,1/3,1000000000000000.25)
    return 8
}
print(show(-0.0),1/0,-1/0,0/0)
print(-5e-324,1.7976931348623157e308,1.0000000000000002)"#,
    ));
    // The .25 tie rounds to the larger shortest decimal. Even the two
    // exponent extremes use fixed notation. Only display hides zero's sign.
    let expected = format!(
        concat!(
            "7 true 0 1.25 0.30000000000000004 0.3333333333333333 1000000000000000.3\n",
            "captured 0 -Infinity\n",
            "8 Infinity -Infinity NaN\n",
            "-0.{}5 17976931348623157{} 1.0000000000000002\n"
        ),
        "0".repeat(323),
        "0".repeat(292),
    );
    assert_eq!(vm, expected);
    success(compile(&p));
    assert_eq!(success(p.app()), expected);
}

#[test]
fn float_display_crosses_binary_exponents_without_losing_adjacent_values() {
    let p = Project::new("jx-float-exponents");
    // Start one exponent above the smallest normal so both neighbors
    // remain adjacent after doubling. Stop at the last finite power.
    let vm = success(p.run(
        r#"
fn check():i32 {
    let a:f64 = 4.4501477170144023e-308
    let b:f64 = 4.450147717014403e-308
    let c:f64 = 4.450147717014404e-308
    for i in 0..2045 {
        print(a, String(b), `x=${c}`)
        a=a*2
        b=b*2
        c=c*2
    }
    return 0
}
check()
print(String(-0.0), String(0/0), String(1/0), String(-1/0))
"#,
    ));
    assert!(vm.ends_with("0 NaN Infinity -Infinity\n"));
    success(compile(&p));
    let elf = success(p.app());
    assert_eq!(vm.lines().count(), 2046);
    assert_eq!(elf.lines().count(), 2046);
    for (i, (expected, actual)) in vm.lines().zip(elf.lines()).enumerate() {
        assert_eq!(actual, expected, "line {}", i + 1);
    }
}

#[test]
fn float_remainder_matches_truncation_across_exponent_extremes() {
    let p = Project::new("jx-float-rem");
    let vm = success(p.run(
        r#"fn rem(x:f64,y:f64):f64 => x%y
print(rem(5.5,2),rem(-5.5,2),rem(5.5,-2),rem(-5.5,-2),7%2.5,-3.5%2)
print(1/rem(-4,2),1/rem(4,-2),1/rem(-0.0,3),rem(1,0),rem(1,-0.0))
print(rem(1/0,3),rem(3,-1/0),rem(0/0,1),rem(1,0/0))
print(rem(1,0.1),rem(1e300,0.1),rem(1.7976931348623157e308,3))
print(1/rem(-1.7976931348623157e308,5e-324),rem(1.5e-323,1e-323)==5e-324)"#,
    ));
    assert_eq!(
        vm,
        concat!(
            "1.5 -1.5 1.5 -1.5 2 -1.5\n",
            "-Infinity Infinity -Infinity NaN NaN\n",
            "NaN 3 NaN NaN\n",
            "0.09999999999999995 0.00011215964963492975 2\n",
            "-Infinity true\n"
        )
    );
    let native = jit(&p);
    assert!(native.status.success(), "{native:?}");
    assert_eq!(native.stdout, vm.as_bytes());
    assert_eq!(native.stderr, b"jit: compiled=1 calls=18\n");
    let hot = isolated(&p, &["run", "main.jx", "--jit-hot=2", "--jit-stats"]);
    assert!(hot.status.success(), "{hot:?}");
    assert_eq!(hot.stdout, vm.as_bytes());
    assert!(
        hot.stderr
            .starts_with(b"jit: compiled=1 calls=17 cold=1 declined=0 ")
    );
    success(compile(&p));
    assert_eq!(success(p.app()), vm);
}

#[test]
fn float_remainder_narrows_only_after_computation() {
    let p = Project::new("jx-float-rem-narrow");
    let vm = p.run(
        r#"fn exact(x:f64,y:f64):i32 => x%y
errdefer print("error", -1/0)
print(exact(-4,2),exact(5.0,3.0))
print(exact(1.0,0))
print(1%0)"#,
    );
    // The zero divisor produces NaN. The first error belongs to the
    // return conversion, before the later integer remainder can run.
    assert_eq!(vm.stdout, b"0 2\nerror -Infinity\n");
    failure(vm.clone(), "1:30: expected an in-range i32 integer");
    let native = jit(&p);
    assert_eq!(native.status, vm.status);
    assert_eq!(native.stdout, vm.stdout);
    assert_eq!(
        native.stderr.strip_prefix(b"jit: compiled=1 calls=3\n"),
        Some(vm.stderr.as_slice())
    );
    success(compile(&p));
    let out = p.app();
    assert_eq!(out.status, vm.status);
    assert_eq!(out.stdout, vm.stdout);
    assert_eq!(out.stderr, vm.stderr);
}

#[test]
fn sparse_named_arguments_keep_order_and_defaults_run_in_the_defining_frame() {
    let p = Project::new("jx-named");
    p.write("dep.jx",r#"
        fn note(x:i32):i32 {print(x);return x}
        export fn show(n:i32, a:i32=note(n+1), b:i32=note(a+2), tag:string=`v${b}`, yes:bool=true):string {
            return yes ? tag+"!" : tag
        }
        export fn walk(n:i32, a:i32, b:i32, weight:i32=a+b):i32 {
            return n==0 ? weight : walk(b:a+1,n:n-1,a:b)
        }
        export fn log(n:i32, x:i32=note(n+1)):i32 {print(x);return x}
    "#);
    p.write(
        "main.jx",
        r#"
        import {show as render,walk,log} from './dep'
        fn note(x:i32):i32 {print(-x);return x}
        print(render(b:note(4),n:note(2),yes:false))
        print(render(3))
        print(walk(10000,1,2))
        defer log(40)
        print(7)
    "#,
    );
    compare(&p, b"-4\n-2\n3\nv4\n4\n6\nv6!\n10003\n7\n41\n41\n");
}

#[test]
fn managed_defaults_use_real_handles_only_when_omitted() {
    let p = Project::new("jx-managed-defaults");
    p.write(
        "main.jx",
        r#"
        import {buffer,close,state} from 'std.resource'
        import {slot,submit,status,startScan,join,shutdown} from 'std.task'
        fn fresh(){print("allocate");return buffer(1)}
        fn run(b=fresh(),q=slot(),t=submit(q,b),w=startScan(q)):string {
            defer shutdown(q)
            print(state(b),status(t))
            return join(w)
        }
        fn cleanup(b=buffer(2),q=slot()):i32 {print(close(b),shutdown(q));return 7}
        defer cleanup()
        parallel all {
            print(run())
            print(run(q:slot(),b:buffer(1)))
        }
    "#,
    );
    compare(
        &p,
        b"allocate\ntransferred started\ncompleted\ntransferred started\ncompleted\ntrue true\n",
    );
}

#[test]
fn failing_default_releases_earlier_lease_and_skips_later_slot() {
    let p = Project::new("jx-managed-default-error");
    p.write(
        "main.jx",
        r#"
        import {buffer,borrowRead,read,tryClose} from 'std.resource'
        import {slot,shutdown} from 'std.task'
        fn later(){print("unexpected");return slot()}
        fn f(b,l=borrowRead(b),n=read(l,2),s=later()):i32 {defer shutdown(s);return n}
        fn inspect(b):bool {print(tryClose(b));return true}
        const b=buffer(1)
        errdefer inspect(b)
        print(f(b))
    "#,
    );
    let output = p.backends();
    assert_eq!(output.stdout, b"true\n");
    failure(output, "buffer index out of bounds");
}

#[test]
fn wide_arguments_survive_tail_transfer_and_cleanup() {
    let p = Project::new("jx-six");
    p.write(
        "main.jx",
        r#"
        fn sum(a:i32,b:i32,c:i32,d:i32,e:i32,f:i32):i32 => a+b*2+c*3+d*4+e*5+f*6
        fn show(a:i32,b:i32,c:i32,d:i32,e:string,f:string):string {
            print(a,b,c,d,e,f)
            return f+e
        }
        fn send(s:string):string => show(f:s+"!",e:s,d:4,c:3,b:2,a:1)
        print(sum(1,2,3,4,5,6))
        print(send("甲"+"乙"))
        defer show(4,3,2,1,"v"+"1","v"+"2")
    "#,
    );
    compare(
        &p,
        "91\n1 2 3 4 甲乙 甲乙!\n甲乙!甲乙\n4 3 2 1 v1 v2\n".as_bytes(),
    );
}

#[test]
fn extra_argument_slots_keep_bits_owners_and_virtual_default_masks() {
    let p = Project::new("jx-extra-slots");
    p.write(
        "main.jx",
        r#"
        fn show(a:i32,b:i32,c:i32,d:i32,e:i32,f:i32,g:string,h:string):string {
            print(a,b,c,d,e,f,g,h)
            return h+g
        }
        fn pass(s:string):string => show(1,2,3,4,5,6,s+"g",s+"h")
        class A { put(a:i32,b:i32,c:i32,d:i32,e:i32,s:string="base"){print(s,e)} }
        class B:A { override put(a:i32,b:i32,c:i32,d:i32,e:i32,s:string="child"){print(s,d)} }
        let items:A[]=[A(),B()]
        for item in items {item.put(1,2,3,4,5); item.put(1,2,3,4,5,"supplied")}
        print(pass("x"+"y"))
        defer show(6,5,4,3,2,1,"a"+"b","c"+"d")
    "#,
    );
    assert_eq!(
        success(p.backends()),
        "base 5\nsupplied 5\nchild 4\nsupplied 4\n1 2 3 4 5 6 xyg xyh\nxyhxyg\n6 5 4 3 2 1 ab cd\n"
    );
    p.write(
        "main.jx",
        r#"
        fn diff(a:i32,b:i32,c:i32,d:i32,e:i32,f:i32,g:f64,h:f64):f64 => g-h
        fn pass(x:f64,y:f64):f64 => diff(1,2,3,4,5,6,y,x)
        fn six(a:i32,b:i32,c:i32,d:i32,e:i32,f:f64):f64 => e+f
        fn seven(a:i32,b:i32,c:i32,d:i32,e:i32,f:f64,g:f64):f64 => f-g
        print(pass(0.125,8.5)==8.375, seven(1,2,3,4,5,six(1,2,3,4,5,0.125),2.5)==2.625)
    "#,
    );
    assert_eq!(success(p.jx(&["main.jx"])), "true true\n");
    success(compile(&p));
    assert_eq!(success(p.app()), "true true\n");
}

#[test]
fn default_argument_masks_preserve_the_last_bit_and_next_word() {
    let p = Project::new("jx-mask-boundary");
    let mut source = String::new();
    for n in [31, 32, 33] {
        let args = (0..n)
            .map(|i| format!("a{i}:i32={i}"))
            .collect::<Vec<_>>()
            .join(",");
        let last = n - 1;
        source.push_str(&format!(
            "fn f{n}({args}):i32 => a0+a{last}\n\
             print(f{n}(),f{n}(a0:1),f{n}(a{last}:42))\n"
        ));
    }
    p.write("main.jx", &source);
    assert_eq!(success(p.backends()), "30 31 42\n31 32 42\n32 33 42\n");
}

#[test]
fn wide_calls_preserve_nested_virtual_tail_and_deferred_arguments() {
    let p = Project::new("jx-wide-nested");
    // Exercise both ends of the transfer area beyond the old 4096-slot cap.
    let params = (0..4100)
        .map(|i| format!("a{i}:i32"))
        .collect::<Vec<_>>()
        .join(",");
    let middle = "0,".repeat(4100 - 8);
    let source = format!(
        "fn wide({params}):i32 {{ print(a0,a6,a4099); return a0+a6+a4099 }}\n\
         class Base {{ calc({params}):i32 => a0+a6+a4099 }}\n\
         class Sub:Base {{ override calc({params}):i32 => a0-a6-a4099 }}\n\
         fn send(b:Base):i32 => b.calc(40,0,0,0,0,0,wide(1,0,0,0,0,0,2,{middle}3),{middle}4)\n\
         const items:Base[]=[Base(),Sub()]\n\
         defer wide(7,0,0,0,0,0,8,{middle}9)\n\
         for item in items {{ print(send(item)) }}\n\
         print(1%0)"
    );
    let vm = p.run(&source);
    assert_eq!(vm.stdout, b"1 2 3\n50\n1 2 3\n30\n7 8 9\n");
    failure(vm.clone(), "remainder by zero");
    success(compile(&p));
    let app = p.app();
    assert_eq!(app.status, vm.status);
    assert_eq!(app.stdout, vm.stdout);
    assert_eq!(app.stderr, vm.stderr);
}

#[test]
fn wide_declarations_are_checked_without_aliasing_the_next_entry() {
    let p = Project::new("jx-wide-check");
    let wide40 = (0..40)
        .map(|i| format!("a{i}:i32={i}"))
        .collect::<Vec<_>>()
        .join(",");
    p.write(
        "main.jx",
        &format!(
            "fn wide({wide40}):i32 => a0+a31+a32+a39\n\
             print(wide(), wide(a31:100, a39:200))\n\
             defer wide(1, 2)"
        ),
    );
    assert_eq!(success(p.backends()), "102 332\n");

    // Standalone x64 frames are no longer capped at 64 KiB.
    let args = (0..16385)
        .map(|i| format!("a{i}:i32"))
        .collect::<Vec<_>>()
        .join(",");
    let mut values = vec!["0"; 16385];
    values[16384] = "42";
    let values = values.join(",");
    p.write(
        "main.jx",
        &format!(
            "fn last(x:i32):i32 => x\nfn wide({args}):i32 => last(a16384)\nprint(wide({values}))"
        ),
    );
    assert_eq!(success(p.jx(&["main.jx"])), "42\n");
    success(compile(&p));
    assert_eq!(success(p.app()), "42\n");
    fs::remove_file(p.0.join("app")).unwrap();

    p.write(
        "main.jx",
        &format!(
            "fn note(x:i32):i32 {{print(x);return 0}}\n\
             fn wide({args}):i32 {{errdefer note(a16384);return 1%0}}\n\
             print(wide({values}))"
        ),
    );
    let vm = p.jx(&["run", "main.jx"]);
    assert!(vm.stdout == b"42\n" && !vm.status.success(), "{vm:?}");
    success(compile(&p));
    let app = p.app();
    assert_eq!(app.status, vm.status);
    assert_eq!(app.stdout, vm.stdout);
    assert_eq!(app.stderr, vm.stderr);

    fs::remove_file(p.0.join("app")).unwrap();
    p.write(
        "main.jx",
        &format!("fn wide({args}):i32 => false\nfn ok():i32=>42\nprint(ok())"),
    );
    failure(compile(&p), "expected i32");
    assert!(!p.0.join("app").exists());
    p.write(
        "main.jx",
        &format!("fn wide({args}):i32 => ok()\nfn ok():i32=>42\nprint(ok())"),
    );
    assert_eq!(success(p.jx(&["main.jx"])), "42\n");
    success(compile(&p));
    assert_eq!(success(p.app()), "42\n");
}

#[test]
fn standalone_rejects_frames_beyond_32_bit_data_space_before_publication() {
    let p = Project::new("jx-frame-data-space");
    let params = (0..31000)
        .map(|i| format!("a{i}:f64=0.0"))
        .collect::<Vec<_>>()
        .join(",");
    p.write(
        "main.jx",
        &format!("fn wide({params}):f64 => a30999\ndefer wide()"),
    );
    for (name, target) in [
        ("linux", "--target=x86_64-linux"),
        ("windows.exe", "--target=x86_64-windows"),
    ] {
        let out = isolated(
            &p,
            &["build", "main.jx", "--backend=jx", target, "-o", name],
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success()
                && stderr.contains("main.jx:")
                && stderr.contains("arena exceeds 32-bit data space"),
            "{out:?}"
        );
        assert!(!p.0.join(name).exists());
    }
}

#[test]
fn variable_frames_match_vm_at_the_exact_mixed_depth_limit() {
    let p = Project::new("jx-variable-frame-depth");
    let params = (0..16384)
        .map(|i| format!("a{i}:i32"))
        .collect::<Vec<_>>()
        .join(",");
    let mut values = vec!["0"; 16384];
    values[16383] = "42";
    let values = values.join(",");
    p.write(
        "main.jx",
        &format!(
            "fn big(n:i32,{params}):i32 => n==0 ? a16383-a16383 : 1+small(n-1)\n\
             fn small(n:i32):i32 => n==0 ? 0 : 1+big(n-1,{values})\n\
             print(big(1023,{values}))\n\
             print(big(1024,{values}))"
        ),
    );
    let vm = p.jx(&["run", "main.jx"]);
    assert_eq!(vm.stdout, b"1023\n");
    failure(vm.clone(), "call depth exceeded");
    success(compile(&p));
    let app = p.app();
    assert_eq!(app.status, vm.status);
    assert_eq!(app.stdout, vm.stdout);
    assert_eq!(app.stderr, vm.stderr);
}

#[test]
fn deferred_calls_count_the_entry_frame_at_the_depth_boundary() {
    for (scope, function_defer) in [("module", false), ("function", true)] {
        for depth in [1022, 1023, 1024] {
            let p = Project::new(&format!("jx-defer-entry-depth-{scope}-{depth}"));
            let registration = if function_defer {
                "fn run():i32 {defer g();print(7);return 0}\nrun()"
            } else {
                "defer g()\nprint(7)"
            };
            p.write(
                "main.jx",
                &format!(
                    "fn f(n:i32):i32 => n == 0 ? 0 : 1 + f(n-1)\n\
                     fn g():i32 {{print(f({depth}));return 0}}\n\
                     {registration}"
                ),
            );
            let vm = p.jx(&["run", "main.jx"]);
            if depth == 1022 {
                assert_eq!(success(vm.clone()), "7\n1022\n");
            } else {
                assert_eq!(vm.stdout, b"7\n");
                failure(vm.clone(), "call depth exceeded");
            }
            success(compile(&p));
            let app = p.app();
            assert_eq!(app.status, vm.status);
            assert_eq!(app.stdout, vm.stdout);
            assert_eq!(app.stderr, vm.stderr);
        }
    }
}

#[test]
fn standalone_accepts_8192_independent_float_literal_arguments() {
    let p = Project::new("jx-wide-float-arguments");
    let params = (0..8192)
        .map(|i| format!("a{i}:f64"))
        .collect::<Vec<_>>()
        .join(",");
    let mut values = vec!["0.0"; 8192];
    values[8191] = "42.0";
    p.write(
        "main.jx",
        &format!(
            "fn wide({params}):f64 => a8191\nprint(wide({}))",
            values.join(",")
        ),
    );
    let vm = p.jx(&["run", "main.jx"]);
    assert_eq!(success(vm), "42\n");
    success(compile(&p));
    assert_eq!(success(p.app()), "42\n");
}

#[test]
fn arbitrary_parameter_counts_preserve_types_defaults_tail_and_virtual_calls() {
    let p = Project::new("jx-wide-abi");
    p.write(
        "main.jx",
        r#"
        struct Tag { label:string, weight:i32 }
        fn add9(a:i32,b:i32,c:i32,d:i32,e:i32,f:i32,g:i32,h:i32,i:i32):i32 => a+b+c+d+e+f+g+h+i
        fn rotate(n:i32,a:i32,b:i32,c:i32,d:i32,e:i32,f:i32,g:string,h:Tag,i:i32[]):string {
            if n == 0 { return `${a}:${f}:${g}:${h.label}:${h.weight}:${i}` }
            return rotate(n-1,b,c,d,e,f,a,g+"!",Tag{label:h.label,weight:h.weight+1},i)
        }
        class Base {
            show(a:i32,b:i32,c:i32,d:i32,e:i32,f:i32,g:i32,h:i32,s:string="base"):string => `${s}:${a+b+c+d+e+f+g+h}`
        }
        class Sub:Base {
            override show(a:i32,b:i32,c:i32,d:i32,e:i32,f:i32,g:i32,h:i32,s:string="sub"):string => `${s}:${h-a}`
        }
        fn log9(a:i32,b:i32,c:i32,d:i32,e:i32,f:i32,g:i32,h:i32,s:string):i32 {
            print(s, a+b+c+d+e+f+g+h)
            return h
        }
        print(add9(1,2,3,4,5,6,7,8,9))
        const arr:i32[]=[3,4]
        print(rotate(6,1,2,3,4,5,6,"x",Tag{label:"k",weight:10},arr))
        const items:Base[]=[Base(),Sub()]
        for it in items {
            print(it.show(1,2,3,4,5,6,7,8))
            print(it.show(1,2,3,4,5,6,7,8,"given"))
        }
        defer log9(1,2,3,4,5,6,7,8,"done"+"!")
    "#,
    );
    assert_eq!(
        success(p.backends()),
        "45\n1:6:x!!!!!!:k:16:[3, 4]\nbase:36\ngiven:36\nsub:7\ngiven:7\ndone! 36\n"
    );

    p.write(
        "main.jx",
        r#"
        fn mix(a:i32,b:i32,c:i32,d:i32,e:i32,f:i32,g:f64,h:f64,i:f64,j:f64):f64 => g+h+i-j
        fn tail_mix(n:i32,a:i32,b:i32,c:i32,d:i32,e:i32,g:f64,h:f64,i:f64,j:f64):f64 {
            return n == 0 ? mix(a,b,c,d,e,0,g,h,i,j) : tail_mix(n-1,a,b,c,d,e,h,i,g,j)
        }
        print(tail_mix(3,1,2,3,4,5,1.25,2.5,4.125,0.375)==7.5)
    "#,
    );
    assert_eq!(success(p.jx(&["main.jx"])), "true\n");
    success(compile(&p));
    assert_eq!(success(p.app()), "true\n");
}

#[test]
fn nested_record_and_container_arrays_preserve_unequal_layouts_display_and_cycles() {
    let p = Project::new("jx-nested-containers");
    p.write(
        "main.jx",
        r#"
        struct Item { value:i32 }
        struct Holder { rows:Item[][], grid:[[i32;2];1], tags:string[][] }
        const a = Item {value:42}
        const pair = [a, a]
        const outer = [pair]
        print(outer[0][1].value)
        print(outer)
        print([pair, pair])

        const rows:Item[][] = [[a], [a, Item{value:7}]]
        rows.push([])
        rows[2].push(Item{value:9})
        print(rows)

        const mixed:[Item[];2] = [[a], []]
        mixed[1] = [Item{value:5}]
        print(mixed)

        const words:string[][] = [["甲", "乙"], []]
        words[1].push("丙")
        const flags:[[bool;2];3] = [[true, false], [false, true], [true, true]]
        const cube:[[[i32;2];1];2] = [[[1, 2]], [[3, 4]]]
        print(words, flags, cube)

        const h = Holder { rows: rows, grid: [[8, 9]], tags: words }
        print(h)
    "#,
    );
    let item42 = "Item {value: 42}";
    let item7 = "Item {value: 7}";
    let item9 = "Item {value: 9}";
    let item5 = "Item {value: 5}";
    let expected = format!(
        "42\n[[{item42}, {item42}]]\n[[{item42}, {item42}], [{item42}, {item42}]]\n\
         [[{item42}], [{item42}, {item7}], [{item9}]]\n\
         [[{item42}], [{item5}]]\n\
         [[甲, 乙], [丙]] [[true, false], [false, true], [true, true]] [[[1, 2]], [[3, 4]]]\n\
         Holder {{rows: [[{item42}], [{item42}, {item7}], [{item9}]], grid: [[8, 9]], tags: [[甲, 乙], [丙]]}}\n"
    );
    assert_eq!(success(p.backends()), expected);

    // Cycle detection across nested dynamic record arrays.
    let p = Project::new("jx-nested-cycle");
    p.write(
        "main.jx",
        r#"
        struct Node { rows:Node[][] }
        const n = Node { rows: [[]] }
        n.rows[0].push(n)
    "#,
    );
    let vm = p.jx(&["main.jx"]);
    failure(vm.clone(), "array push would create a cycle");
    success(compile(&p));
    let app = p.app();
    assert_eq!(app.status.code(), Some(1));
    assert_eq!(app.stderr, vm.stderr);

    // Unconstrained fixed outer array holding dynamic record arrays.
    let p = Project::new("jx-nested-constraint");
    p.write(
        "main.jx",
        r#"
        struct Item { value:i32 }
        const dyn_row:Item[] = [Item{value:1}]
        const rows = [dyn_row]
        rows[0] = [Item{value:2}]
    "#,
    );
    failure(
        compile(&p),
        "strict AOT cannot prove the nested array constraint; add an explicit array type",
    );
    assert!(!p.0.join("app").exists());

    // 63 array layers (64 type levels) succeed; 64 array layers (65 type levels) fail.
    let p = Project::new("jx-nested-depth");
    let mut deep = String::from("struct Leaf { v:i32 }\nconst a0 = Leaf { v: 7 }\n");
    for i in 1..=63 {
        deep.push_str(&format!("const a{i} = [a{}]\n", i - 1));
    }
    p.write(
        "main.jx",
        &format!(
            "{deep}const mid = a63{}\nprint(mid{}.v)\nprint(a63)\n",
            "[0]".repeat(32),
            "[0]".repeat(31)
        ),
    );
    let deep_expected = format!("7\n{}Leaf {{v: 7}}{}\n", "[".repeat(63), "]".repeat(63));
    assert_eq!(success(p.jx(&["main.jx"])), deep_expected);
    success(compile(&p));
    assert_eq!(success(p.app()), deep_expected);

    let p = Project::new("jx-nested-depth-limit");
    p.write("main.jx", &format!("{deep}const a64 = [a63]\nprint(a64)\n"));
    failure(
        compile(&p),
        "strict AOT type nesting limit exceeded (maximum 64 levels)",
    );
    assert!(!p.0.join("app").exists());
}

#[test]
fn argument_narrowing_runs_after_explicit_expressions_and_depth_check() {
    let p = Project::new("jx-call-cast");
    let vm = p.run(
        r#"
        fn take(a:i32,b:i32):i32 => a+b
        fn call(n:f64):i32 => take(b:1,a:n)
        fn wide(a:i32,b:i32,c:i32,d:i32,e:f64,f:f64):f64 => e+f
        print(call(4.0),wide(0,0,0,0,1.25,2.5)==3.75)
        print(call(2.5))
    "#,
    );
    assert_eq!(vm.stdout, b"5 true\n");
    failure(vm.clone(), "expected an in-range i32 integer");
    let jit_result = jit(&p);
    assert!(
        jit_result.stderr.starts_with(b"jit: compiled=2 calls=2\n"),
        "{jit_result:?}"
    );
    assert!(jit_result.stderr.ends_with(&vm.stderr));
    success(compile(&p));
    assert_eq!(p.app().stderr, vm.stderr);
    for (body, expected) in [
        (
            "fn note():i32 {print(8);return 2}\nprint(take(1.5,note()))",
            "expected an in-range i32 integer",
        ),
        (
            "fn f(n:i32):i32 => n==0 ? 1+take(1.5,0) : 1+f(n-1)\nprint(f(1023))",
            "call depth exceeded",
        ),
        (
            "fn f(n:i32):i32 => n==0 ? take(1.5,0) : 1+f(n-1)\nprint(f(1023))",
            "expected an in-range i32 integer",
        ),
    ] {
        let p = Project::new("jx-cast-order");
        let vm = p.run(&format!("fn take(a:i32,b:i32):i32 => a+b\n{body}"));
        failure(vm.clone(), expected);
        success(compile(&p));
        for out in [isolated(&p, &["run", "main.jx", "--jit"]), p.app()] {
            assert_eq!(out.status, vm.status);
            assert_eq!(out.stdout, vm.stdout);
            assert_eq!(out.stderr, vm.stderr, "{body}");
        }
    }
}

#[test]
fn narrowing_requires_an_exact_integer_and_preserves_annotation_positions() {
    let p = Project::new("jx-narrow");
    let header = "fn cast(x:f64):i32 => x\nfn half(x:i32):i32 {return x/2}\nfn local(x:f64):i32 {let n:i32=x;return n}\nfn store(x:f64):i32 {let n:i32=0;n=x;return n}\n";
    let good = "print(cast(-2147483648.0),cast(2147483647.0),half(-6),local(-0.0),store(0.0))";
    let src = format!("{header}{good}");
    let vm = p.run(&src);
    assert_eq!(vm.stdout, b"-2147483648 2147483647 -3 0 0\n", "{vm:?}");
    let out = jit(&p);
    assert_eq!(out.stderr, b"jit: compiled=4 calls=5\n");
    assert_eq!(out.stdout, vm.stdout);
    success(compile(&p));
    assert_eq!(success(p.app()).as_bytes(), vm.stdout);
    for (i, bad) in [
        "half(5)",
        "cast(2147483648.0)",
        "local(-2147483649.0)",
        "store(0/0)",
        "cast(1/0)",
        "cast(-1/0)",
    ]
    .into_iter()
    .enumerate()
    {
        let p = Project::new(&format!("jx-narrow-error-{i}"));
        let vm = p.run(&format!("{src}\nprint({bad})"));
        failure(vm.clone(), "expected an in-range i32 integer");
        let out = jit(&p);
        assert_eq!(out.status, vm.status);
        assert_eq!(out.stdout, vm.stdout);
        assert!(out.stderr.starts_with(b"jit: compiled=4 calls=6\n"));
        assert!(out.stderr.ends_with(&vm.stderr), "{bad}: {out:?} vs {vm:?}");
        success(compile(&p));
        let out = p.app();
        assert_eq!(out.status, vm.status);
        assert_eq!(out.stdout, vm.stdout);
        assert_eq!(out.stderr, vm.stderr, "{bad}");
    }
}

#[test]
fn float_results_do_not_mask_inner_integer_errors() {
    let p = Project::new("jx-float-fault");
    let vm=p.run("fn f(x:i32):f64 => (x+1)/2\nfn g(x:i32):f64 => f(x)+0.5\nprint(g(3)>0)\nprint(g(2147483647)>0)");
    failure(vm.clone(), "i32 overflow");
    let native = jit(&p);
    assert_eq!(native.stdout, b"true\n");
    assert!(native.stderr.starts_with(b"jit: compiled=2 calls=2\n"));
    assert!(native.stderr.ends_with(&vm.stderr));
    success(compile(&p));
    let out = p.app();
    assert_eq!(out.status, vm.status);
    assert_eq!(out.stdout, vm.stdout);
    assert_eq!(out.stderr, vm.stderr);
}

#[test]
fn cleanup_captures_values_and_exits_only_crossed_scopes() {
    let p = Project::new("jx-cleanup");
    p.write(
        "main.jx",
        r#"
        fn put(a:i32[], n:i32):i32 => a.push(n)
        fn nest(a:i32[], n:i32):i32 {
            defer put(a,n)
            if n==0 {return a.length}
            return nest(a,n-1)
        }
        const a:i32[]=[]
        print(nest(a,3),a.length,a[0],a[3])
        defer print("outer")
        for i in 0..4 {
            let x=i
            defer print("end",x)
            x=99
            switch (i) {
                case 0: defer print("first");
                case 1: defer print("skip"); continue;
                default: defer print("last"); break;
            }
            {defer print("break");break;}
        }
    "#,
    );
    compare(
        &p,
        b"0 4 0 3\nfirst\nskip\nend 0\nskip\nend 1\nlast\nbreak\nend 2\nouter\n",
    );
}

#[test]
fn cleanup_failure_unwinds_once_with_the_first_source_and_no_replay() {
    for (i, (expr, reason)) in [("1", "remainder by zero"), ("2147483647", "i32 overflow")]
        .into_iter()
        .enumerate()
    {
        let p = Project::new(&format!("jx-unwind-{i}"));
        p.write(
            "lib.jx",
            r#"
            export fn finish(n:i32):i32 {
                defer print("done",n)
                errdefer print("failed",n)
                return 1%n
            }
        "#,
        );
        p.write(
            "main.jx",
            &format!(
                r#"
            import {{finish as clean}} from './lib'
            fn f(n:i32):i32 {{
                defer print("first")
                errdefer print("rollback")
                defer clean(0)
                defer clean(1)
                return n+1
            }}
            errdefer print("outer")
            print(f({expr}))
        "#
            ),
        );
        let reference = p.both();
        assert_eq!(
            reference.stdout,
            b"done 1\nfailed 0\ndone 0\nrollback\nfirst\nouter\n"
        );
        failure(reference.clone(), reason);
        success(compile(&p));
        let out = p.app();
        assert_eq!(out.status, reference.status);
        assert_eq!(out.stdout, reference.stdout);
        assert_eq!(out.stderr, reference.stderr);
    }
}

#[test]
fn cleanup_depth_and_ordinary_depth_have_independent_budgets() {
    for (i, (src, reason)) in [
        ("fn again():i32{defer again();return 0;} errdefer print(1);defer again();", "cleanup depth exceeded"),
        ("fn note(i:i32):i32 {print(i);return 0}\nfn f(n:i32):i32 {errdefer note(n);return n==0 ? 0 : f(n-1)}\nprint(f(1025))", "call depth exceeded"),
        ("fn mark(i:i32):i32 {print(i);return i}\ndefer print(7);errdefer print(mark(1),1%mark(0),mark(2))", "remainder by zero"),
    ].into_iter().enumerate() {
        let p=Project::new(&format!("jx-cleanup-depth-{i}"));
        let vm=p.run(src);
        failure(vm.clone(),reason);
        success(compile(&p));
        let out=p.app();
        assert_eq!(out.status,vm.status);
        assert_eq!(out.stderr,vm.stderr);
        assert_eq!(out.stdout,vm.stdout);
    }
}

#[test]
fn cleanup_output_error_does_not_replace_an_earlier_fault() {
    for (i, action) in [
        "defer print(1)",
        "print(\"hello\",2)",
        "print(1%0)",
        "const a=['s'+'!'];defer print(a)",
        "const a:i32[]=[];print(a,3)",
    ]
    .iter()
    .enumerate()
    {
        let p = Project::new(&format!("jx-output-fault-{i}"));
        p.write("main.jx", &format!("errdefer print(0);{action}"));
        success(compile(&p));
        let run = |cmd: &mut Command| {
            cmd.current_dir(&p.0)
                .stdout(fs::File::options().write(true).open("/dev/full").unwrap())
                .output()
                .unwrap()
        };
        let vm = run(Command::new(JX).arg("main.jx"));
        let out = run(&mut Command::new(p.0.join("app")));
        failure(
            vm.clone(),
            if i == 2 {
                "remainder by zero"
            } else {
                "os error 28"
            },
        );
        assert_eq!(out.status, vm.status);
        assert_eq!(out.stderr, vm.stderr);
    }
}

#[test]
fn unicode_operations_compare_contents_and_count_scalars() {
    let p = Project::new("jx-utf8");
    p.write(
        "main.jx",
        r#"
        let s = "甲🙂" + "é甲"
        const old = String(s)
        s = s.slice(1,4)
        print(old, old.length, s, s.length, old[1], s[2])
        print(s.indexOf("é"), old.indexOf("́甲"), old.indexOf("🙂甲"), old.indexOf(""))
        print("".indexOf(""), "".indexOf(old), old.slice(5,5)=="", s.slice(1,3)!="é")
        print(old=="甲🙂é甲",old.slice(0,2)==("甲"+"🙂"),old!=s,old==false,``=="")
        print(`${-2147483648}:${2147483647}/${true}/${false}`,String(0),String(-1))
        switch(s){case "🙂é":print(7);break;default:print(8)}
    "#,
    );
    compare(&p,"甲🙂é甲 5 🙂é 3 🙂 ́\n1 3 -1 0\n0 -1 true true\ntrue true true false true\n-2147483648:2147483647/true/false 0 -1\n7\n".as_bytes());
}

#[test]
fn text_handles_survive_frames_aliases_and_cleanups() {
    let p = Project::new("jx-text-frames");
    p.write(
        "main.jx",
        r#"
        fn left(n:i32,s:string):string => n==0 ? s : right(n-1,s)
        fn right(n:i32,s:string):string => n==0 ? s : left(n-1,s)
        fn join(n:i32,s:string):string => n==0 ? s : join(n-1,s)+"!"
        fn note(s:string):string {print(s);return s+"?"}
        fn tag(n:i32):string {
            let s=`🙂${n}`
            defer note(s)
            const parts:[string;2]=[s,s]
            const alias=parts
            alias[0]+="好"
            const [a,b]=parts
            parts[1]=parts[0]
            parts[0]=parts[0]
            s="gone"
            return a+"/"+b+"/"+alias[1]
        }
        const result=left(10000,tag(42))
        print(join(3,result),result)
        let last=""
        for i in 0..1024 {const v=[last,String(i)];last=v[1]}
        print(last)
    "#,
    );
    compare(
        &p,
        "🙂42\n🙂42好/🙂42/🙂42好!!! 🙂42好/🙂42/🙂42好\n1023\n".as_bytes(),
    );
}

#[test]
fn text_page_boundaries_and_faults_preserve_the_first_error() {
    let p = Project::new("jx-text-page");
    p.write("main.jx",&format!("const s='{}'+'🙂'\nlet t=s+'a'\nprint(s.length,s[4080],s.slice(4081,4081)=='',t[4081])\nfor i in 0..100 {{t=s+String(i)}}\nprint(t.length,t.indexOf('🙂99'))", "x".repeat(4080)));
    compare(&p, "4081 🙂 true a\n4083 4080\n".as_bytes());
    for bad in [
        "s[-1]",
        "s[2]",
        "s.slice(-1,1)",
        "s.slice(1,0)",
        "s.slice(2,3)",
    ] {
        let p = Project::new("jx-text-bounds");
        p.write("main.jx",&format!("fn f(s:string):string {{errdefer print(s);return {bad}}}\nprint(7)\nprint(f('甲'+'🙂'))"));
        let vm = p.both();
        assert_eq!(vm.status.code(), Some(1));
        assert_eq!(vm.stdout, "7\n甲🙂\n".as_bytes());
        success(compile(&p));
        let out = p.app();
        assert_eq!(out.status, vm.status);
        assert_eq!(out.stdout, vm.stdout);
        assert_eq!(out.stderr, vm.stderr);
    }
}

#[test]
fn array_iteration_keeps_a_live_cursor_and_fixed_parameters_borrow_the_caller() {
    let p = Project::new("jx-array-iteration");
    p.write(
        "main.jx",
        r#"
        fn set(a:[string;2], v:string):string { a[1]=v+"!"; return a[0] }
        fn sum(a:[i32;3], n:i32):i32 {
            if n>0 {return sum(a,n-1)}
            let total=0
            for v,i in a {a[i]+=v;total+=v}
            return total
        }
        let a=[1,2,3]
        const v=["a"+"b","c"]
        print(v,set(v,"好"),sum(a,20000),a)
        const empty:i32[]=[]
        const b:i32[]=[1,2,3]
        const alias=b
        for v,i in b {if i==0 {alias[1]=9;alias.push(10);continue}; print(i,v)}
        for v in b { print(v,b.pop()) }
        print(empty,b)
        defer print(a,v)
    "#,
    );
    compare(
        &p,
        "[ab, 好!] ab 6 [2, 4, 6]\n1 9\n2 3\n1 10\n9 3\n[] [1, 9]\n[2, 4, 6] [ab, 好!]\n"
            .as_bytes(),
    );
    let p = Project::new("jx-array-stack");
    p.write(
        "main.jx",
        "const a=[1,-2,3]; const t=['x','甲']; print(a,t)",
    );
    compare(&p, "[1, -2, 3] [x, 甲]\n".as_bytes());
}

#[test]
fn record_cells_keep_nominal_identity_while_globals_and_array_entries_change() {
    let p = Project::new("jx-records");
    p.write(
        "shapes.jx",
        r#"
        export struct Pair { x:i32, length:i32, live:bool }
        export let count=0
        export fn note(x:i32):i32 {count=count*10+x;return x}
        export fn read({x,length:n}:Pair, [a,b]:[i32;2], scale:i32=n):i32 => (a*x+b)*scale
        export fn remember(p:Pair):Pair {print(p.x,p.live);return p}
    "#,
    );
    p.write(
        "main.jx",
        r#"
        import { Pair as Entry, note, count as trace, read, remember } from './shapes'
        struct Pair { x:i32, length:i32, live:bool }
        const key=Entry{length:note(3),live:true,x:note(2)}
        const other=Pair{x:2,length:3,live:true}
        const weights=[5,1]
        const rows:Entry[]=[key]
        defer remember(key)
        print(trace,key==other,read(key,weights))
        for i in 1..4097 {rows.push(Entry{x:i,length:1,live:false})}
        const saved=rows.pop()
        rows[0]=saved
        rows[1]=rows[1]
        saved.x++
        rows[0].live=true
        key.live=false
        print(rows.length,rows[0]==saved,saved.live,rows[0].x,rows[1].x)
        let text='甲'+'🙂'
        fn clear():string {text='';return 'ok'}
        for ch,i in text {print(i,ch,clear())}
        print(text.length)
    "#,
    );
    compare(
        &p,
        "32 false 33\n4096 true true 4097 1\n0 甲 ok\n1 🙂 ok\n0\n2 false\n".as_bytes(),
    );
}

#[test]
fn virtual_tail_dispatch_changes_layout_without_consuming_a_second_frame() {
    let p = Project::new("jx-virtual-tail");
    p.write(
        "main.jx",
        r#"
        interface Hop { jump(n:i32):i32 }
        class A : Hop { jump(n) => n==0 ? 11 : turn(n-1) }
        class B : Hop { jump(n) => n==0 ? 22 : turn(n-1) }
        const hops:Hop[]=[A(),B()]
        fn turn(n:i32):i32 => hops[n%2].jump(n)
        const first=hops[0]
        print(turn(100000))
        hops[0]=hops.pop()
        print(first==hops[0],hops[0].jump(0))
    "#,
    );
    compare(&p, b"11\nfalse 22\n");
}

#[test]
fn rejected_record_layouts_never_alias_or_leave_an_executable() {
    for src in [
        "struct A{x:i32}\nstruct B{x:i32}\nfn get(a:A):i32=>a.x\nprint(get(B{x:2}))",
        "interface T { get():i32 }\nclass C {get()=>42}\nconst a:T[]=[C()]\nprint(a[0].get())",
        "struct R{x:i32}\nconst r=R{x:3}\nprint(r.y)",
        "struct R{x:i32}\nconst r=R{x:3}\nr.x=true",
        "class C {compareTo(x:i32)=>true}\nprint(C()<3)",
        "class C {}\nprint(C()<3)",
    ] {
        let p = Project::new("jx-reject-record");
        p.write("main.jx", src);
        let out = compile(&p);
        assert_eq!(out.status.code(), Some(1), "{src}: {out:?}");
        assert!(out.stdout.is_empty() && !out.stderr.is_empty() && !p.0.join("app").exists());
    }
}

#[test]
fn fresh_containers_can_escape_rebind_and_travel_through_tail_calls() {
    let p = Project::new("jx-array-ownership");
    p.write(
        "main.jx",
        r#"
        fn row(i:i32):i32[] {const v:i32[]=[i];return v}
        fn get(a:[i32;1]):i32=>a[0]
        fn f(n:i32):i32 {const a=[n];return get(a)}
        fn wrap(n:i32):[i32;1] {const a=[n];return a}
        let outer=[1]
        let saved=outer
        let grid:i32[][]=[]
        for i in 0..4 {
            const next=[i]
            saved=outer
            outer=next
            const a:i32[]=[]
            a.push(f(i))
            grid.push(a)
        }
        const first=grid[0]
        grid[0]=row(99)
        let words:string[]=['a','b'+'c']
        words[1]+='d'
        const square:[[i32;2];2]=[[1,2],[3,4]]
        square[1][0]+=7
        print(saved,outer,first,grid[0],grid[1],grid.pop(),wrap(6),words,square[1])
    "#,
    );
    compare(&p, b"[2] [3] [0] [99] [1] [3] [6] [a, bcd] [10, 4]\n");
}

#[test]
fn shared_descendants_are_not_cycles_and_failed_edges_are_not_published() {
    for (i, write) in [
        "child.kids.push(root)",
        "child.kids[0]=root",
        "child.kids=root.kids",
    ]
    .iter()
    .enumerate()
    {
        let p = Project::new(&format!("jx-graph-check-{i}"));
        p.write(
            "main.jx",
            &format!(
                r#"
            struct Node {{ name:string,kids:Node[] }}
            fn make(i:i32):Node=>Node{{name:`n${{i}}`,kids:[]}}
            fn show(node:Node):i32 {{print(node.name,node.kids.length,node.kids[0].name);return 0}}
            fn link(child:Node,root:Node):i32 {{ {write};return 1 }}
            const leaf=make(1)
            const child=make(2)
            const root=make(3)
            child.kids.push(leaf)
            root.kids.push(child)
            root.kids.push(child)
            root.kids.push(leaf)
            defer show(child)
            print(root.kids[1]==child,root.kids[2]==leaf)
            print(link(child,root))
        "#
            ),
        );
        let out = p.backends();
        assert_eq!(out.stdout, b"true true\nn2 1 n1\n");
        failure(out, "would create a cycle");
    }
}

#[test]
fn fresh_array_packs_keep_order_and_reclaim_deep_shared_graphs() {
    let p = Project::new("jx-fresh-pack");
    p.write(
        "main.jx",
        r#"
        let events=0
        fn mark(n:i32):i32 {events=events*10+n;return n}
        let a:i32[]=[mark(1),mark(2)]
        const old=a
        a=[mark(3),a[0],mark(4)]
        print(events,a,old)
    "#,
    );
    assert_eq!(success(p.backends()), "1234 [3, 1, 4] [1, 2]\n");
    // Rechecking reachability for each insertion into an unpublished array
    // makes building this shared chain quadratic. Neither traversal recurses.
    p.write(
        "main.jx",
        r#"
        struct Link {n:i32,kids:Link[]}
        fn chain(count:i32):i32 {
            let a=Link{n:0,kids:[]}
            for i in 1..count {a=Link{n:i,kids:[a,a]}}
            const root=Link{n:count,kids:[]}
            root.kids.push(a)
            root.kids[0]=a
            return root.kids[0].kids[1].n
        }
        print(chain(4096),chain(4096))
    "#,
    );
    success(compile(&p));
    assert_eq!(success(p.app()), "4094 4094\n");
}

#[test]
fn display_walk_revisits_shared_children_and_restores_links_before_mutation() {
    let p = Project::new("display-links");
    p.write(
        "main.jx",
        r#"
        struct Node {name:string, kids:Node[], flag:bool, nums:i32[]}
        fn make(i:i32):Node=>Node{name:`n${i}`,kids:[],flag:i<2,nums:[i,-1]}
        const root=make(0);const leaf=make(2)
        root.kids.push(leaf);root.kids.push(leaf)
        print(root,root.kids)
        root.kids.pop();defer print(root)
        leaf.name="changed"
    "#,
    );
    let leaf = "Node {name: n2, kids: [], flag: false, nums: [2, -1]}";
    let changed = leaf.replace("n2", "changed");
    let expected = format!(
        "Node {{name: n0, kids: [{leaf}, {leaf}], flag: true, nums: [0, -1]}} [{leaf}, {leaf}]\nNode {{name: n0, kids: [{changed}], flag: true, nums: [0, -1]}}\n"
    );
    compare(&p, expected.as_bytes());
}

#[test]
fn integer_array_text_is_a_snapshot_even_across_page_boundaries() {
    let p = Project::new("jx-array-text");
    p.write(
        "main.jx",
        r#"
        const a:i32[]=[]
        fn bump():i32 {a[0]++;return a[0]}
        print(String(a),String([-2147483648,0,2147483647]))
        a.push(1)
        print(`前${a} ${bump()} ${a}`,String(a))
        for i in 0..1024 {a.push(-2147483648)}
        const s=String(a)
        a[0]=9
        print(s.length,s.slice(0,5),s.slice(s.length-3,s.length),a[0])
    "#,
    );
    assert_eq!(
        success(p.backends()),
        "[] [-2147483648, 0, 2147483647]\n前[1] 2 [2] [2]\n13315 [2, - 48] 9\n"
    );
}

#[test]
fn universal_string_conversion_matches_display_across_containers_unicode_and_deep_graphs() {
    let p = Project::new("jx-universal-string");
    p.write(
        "main.jx",
        r#"
        struct P { x:i32, name:string }
        struct Boxed { rows:P[][], flags:[bool;2] }
        const p = P { x: 1, name: "你好" }
        const sp = String(p)
        print(sp, sp.length, sp.slice(15, 17))
        const empty2d:i32[][] = []
        const grid:i32[][] = [[1, 2], []]
        const flags = [true, false]
        const words:string[][] = [["甲", "乙"], []]
        const b = Boxed { rows: [[p, p], []], flags: flags }
        print(String(empty2d), String(grid), String(flags), String(words))
        print(`B=${b}`)
        defer print("after", String(flags))
    "#,
    );
    let p_str = "P {x: 1, name: 你好}";
    let expected = format!(
        "{p_str} 18 你好\n[] [[1, 2], []] [true, false] [[甲, 乙], []]\n\
         B=Boxed {{rows: [[{p_str}, {p_str}], []], flags: [true, false]}}\n\
         after [true, false]\n"
    );
    assert_eq!(success(p.backends()), expected);

    // Deep recursive record formatting into a string uses the intrusive worklist.
    let p = Project::new("jx-deep-string");
    p.write(
        "main.jx",
        r#"
        struct Link { n:i32, next:Link[] }
        let a = Link { n: 0, next: [] }
        for i in 1..2000 { a = Link { n: i, next: [a] } }
        const s = String(a)
        print(s.length, s.slice(0, 18), a.n)
    "#,
    );
    let vm = success(p.jx(&["main.jx"]));
    assert_eq!(vm, "46890 Link {n: 1999, nex 1999\n");
    success(compile(&p));
    assert_eq!(success(p.app()), vm);
}

#[test]
fn staged_results_survive_nested_literals_recursion_and_deferred_calls() {
    let p = Project::new("jx-staged-nested");
    // Keep the initializer and parent batches live during both bridge's
    // recursive call and its cleanup. Only the deferred edge reaches leaf.
    let row = (0..257)
        .map(|i| format!("id(n+{i})"))
        .collect::<Vec<_>>()
        .join(",");
    let outer = (0..513)
        .map(|i| format!("id({i})"))
        .collect::<Vec<_>>()
        .join(",");
    let inner = (0..257)
        .map(|i| format!("id({})", i + 1000))
        .collect::<Vec<_>>()
        .join(",");
    p.write(
        "main.jx",
        &format!(
            r#"
            fn id(n:i32):i32 => n
            fn rec(n:i32):i32 {{
                const a=[{row},n,n>0 ? rec(n-1) : 0]
                for i in 0..257 {{if a[i]!=i+n {{print("wrong",n,i)}}}}
                return a[257]+a[258]
            }}
            fn leaf():i32 {{
                const a=[{inner}]
                print(a[0],a[256])
                return 0
            }}
            fn bridge(n:i32):i32 {{
                defer leaf()
                const a=[{row},rec(n)]
                for i in 0..257 {{if a[i]!=i+n {{print("wrong bridge",i)}}}}
                return a[257]
            }}
            fn parent(n:i32):i32 {{
                const a=[{row},bridge(8)]
                for i in 0..257 {{if a[i]!=i+n {{print("wrong parent",i)}}}}
                return a[257]
            }}
            fn log(n:i32):i32 {{print(rec(n));return n}}
            defer log(4)
            const outer:i32[]=[{outer},parent(500),[{inner}][256]]
            for i in 0..513 {{if outer[i]!=i {{print("wrong",i)}}}}
            print(outer.length,outer[513],outer[514])
            "#
        ),
    );
    compare(&p, b"1000 1256\n515 36 1256\n10\n");
}

#[test]
fn staged_results_in_deep_cleanup_use_full_width_addresses() {
    let p = Project::new("jx-staged-cleanup");
    // Reserving big's 128 KiB in every frame used to push the last
    // invocation's staging area above 4 GiB, even though big runs once.
    let calls = (0..32768)
        .map(|n| format!("id({n})"))
        .collect::<Vec<_>>()
        .join(",");
    p.write(
        "main.jx",
        &format!(
            r#"
            fn id(n:i32):i32 => n
            fn big():i32 {{
                const a:i32[]=[{calls}]
                for i in 0..32768 {{if a[i]!=i {{return -1}}}}
                return a[32767]
            }}
            fn run(n:i32):i32 {{
                if n>0 {{defer run(n-1);return n}}
                print(big())
                return 0
            }}
            print(run(15))
        "#,
        ),
    );
    assert_eq!(success(p.jx(&["main.jx"])), "32767\n15\n");
    success(compile(&p));
    // Use MemSiz, not FileSiz: the writable segments are demand-zero.
    let headers = success(
        Command::new("readelf")
            .env("LC_ALL", "C")
            .arg("-lW")
            .arg(p.0.join("app"))
            .output()
            .unwrap(),
    );
    let writable: u64 = headers
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>())
        .filter(|row| row.first() == Some(&"LOAD") && row[6].contains('W'))
        .map(|row| u64::from_str_radix(row[5].trim_start_matches("0x"), 16).unwrap())
        .sum();
    assert!(
        (1..64 * 1024 * 1024).contains(&writable),
        "{writable} bytes"
    );
    assert_eq!(success(p.app()), "32767\n15\n");
}

#[test]
fn staged_text_results_outlive_reused_slots_and_array_replacements() {
    let p = Project::new("jx-staged-text");
    let calls = (0..257)
        .map(|i| format!("make({i})"))
        .collect::<Vec<_>>()
        .join(",");
    p.write(
        "main.jx",
        &format!(
            r#"
            fn make(i:i32):string => "🙂"+String(i)
            fn build():string[] => [{calls}]
            const a=build()
            const b=build()
            const t=a[255]
            a[255]="replaced"
            a.push(a[0])
            print(a.length,a[0],a[255],a[256],a[257],t,b[255])
        "#
        ),
    );
    compare(&p, "258 🙂0 replaced 🙂256 🙂0 🙂255 🙂255\n".as_bytes());

    // More text arguments and results than can fit in a single frame.
    let p = Project::new("jx-wide-text");
    let echoes = vec!["echo(\"a\")"; 8192].join(",");
    let generated = (0..8193)
        .map(|i| format!("make({i})"))
        .collect::<Vec<_>>()
        .join(",");
    p.write(
        "main.jx",
        &format!(
            r#"
            fn echo(s:string):string => s
            fn make(i:i32):string => "p"+String(i)
            const a:string[]=[{echoes}]
            print(a.length,a[8191])
            const b=[{generated}]
            for i in 0..8193 {{if b[i]!=make(i) {{print(i)}}}}
            print(b.length,b[0],b[8192])
        "#
        ),
    );
    let expected = "8192 a\n8193 p0 p8192\n";
    assert_eq!(success(p.jx(&["main.jx"])), expected);
    success(compile(&p));
    assert_eq!(success(p.app()), expected);
}

#[test]
fn staged_text_cleanup_preserves_the_first_error_and_outer_owner() {
    let p = Project::new("jx-staged-text-error");
    let calls = vec!["echo(s)"; 257].join(",");
    p.write(
        "main.jx",
        &format!(
            r#"
            fn echo(s:string):string => s
            fn fail(i:i32):string {{print(i);return String(1%i)}}
            fn build(s:string):string[] {{return [{calls},fail(0),fail(1)]}}
            const owner="saved"+String(42)
            errdefer print(owner)
            print(build(owner))
        "#
        ),
    );
    let output = p.backends();
    assert_eq!(output.stdout, b"0\nsaved42\n");
    failure(output, "remainder by zero");
}

#[test]
fn staged_records_fill_an_array_larger_than_the_available_frame() {
    let p = Project::new("jx-wide-records");
    let records = (0..16_384)
        .map(|i| format!("P{{x:{i}}}"))
        .collect::<Vec<_>>()
        .join(",");
    p.write(
        "main.jx",
        &format!(
            r#"
            struct P {{ x:i32 }}
            const a:P[]=[{records}]
            for i in 0..16384 {{if a[i].x!=i {{print(i)}}}}
            print(a.length,a[16383].x)
        "#
        ),
    );
    let expected = "16384 16383\n";
    assert_eq!(success(p.jx(&["main.jx"])), expected);
    success(compile(&p));
    assert_eq!(success(p.app()), expected);
}

#[test]
fn staged_records_preserve_aliases_and_owned_fields_across_slot_reuse() {
    let p = Project::new("jx-staged-record-alias");
    let calls = (2..256)
        .map(|i| format!("make({i})"))
        .collect::<Vec<_>>()
        .join(",");
    // The direct local read interrupts the staged run without taking a
    // batch slot. Both ends of the first batch return the same record.
    p.write(
        "main.jx",
        &format!(
            r#"
            struct P {{ x:i32, name:string }}
            struct Box {{ item:P }}
            fn make(i:i32):P => P{{x:i,name:"v"+String(i)}}
            fn echo(p:P):P => p
            fn build(p:P):P[] => [echo(p),p,{calls},echo(p),make(257),Box{{item:p}}.item]
            const owner=make(42)
            const a=build(owner)
            const b=build(owner)
            a[0].x++
            a[0]=a[255]
            a[0].name="changed"
            print(a.length,a[1].x,a[256]==owner,a[258]==owner,b[0].x)
            print(a[2],a[255],b[255],a[257])
        "#
        ),
    );
    assert_eq!(
        success(p.backends()),
        concat!(
            "259 43 true true 43\n",
            "P {x: 2, name: v2} P {x: 255, name: changed} ",
            "P {x: 255, name: v255} P {x: 257, name: v257}\n"
        )
    );
}

#[test]
fn staged_records_keep_the_outer_owner_alive_during_error_cleanup() {
    let p = Project::new("jx-staged-record-error");
    let calls = vec!["echo(p)"; 257].join(",");
    p.write(
        "main.jx",
        &format!(
            r#"
            struct P {{ name:string }}
            fn echo(p:P):P => p
            fn fail(i:i32):P {{print(i);return P{{name:String(1%i)}}}}
            fn build(p:P):P[] {{
                errdefer print(p.name)
                return [{calls},fail(0),fail(1)]
            }}
            const owner=P{{name:"saved"+String(42)}}
            errdefer print(owner)
            print(build(owner))
        "#
        ),
    );
    let result = p.backends();
    assert_eq!(result.stdout, b"0\nsaved42\nP {name: saved42}\n");
    failure(result, "remainder by zero");
}

#[test]
fn staged_nested_rows_keep_aliases_across_inner_batches() {
    let p = Project::new("jx-staged-rows");
    let rows = vec!["echo(row)"; 256].join(",");
    let items = vec!["copy(item)"; 256].join(",");
    p.write(
        "main.jx",
        &format!(
            r#"
        struct P {{ x:i32 }}
        fn echo(r:P[]):P[] => r
        fn copy(p:P):P => p
        fn build(row:P[],item:P):P[][] => [{rows},[{items}],echo(row)]
        const p=P{{x:11}}
        const a=build([p],p)
        a[0].push(P{{x:8}})
        a[256][255].x++
        print(a.length,a[255].length,a[257][1].x,a[256].length,a[0][0].x,p.x)
    "#
        ),
    );
    assert_eq!(success(p.backends()), "258 2 8 256 12 12\n");
}

#[test]
fn staged_boolean_results_keep_local_reads_and_first_error() {
    let p = Project::new("jx-staged-bools");
    let flags = (0..257)
        .map(|i| format!("odd({i}),local,false"))
        .collect::<Vec<_>>()
        .join(",");
    p.write(
        "main.jx",
        &format!(
            r#"
            fn odd(n:i32):bool => n%2!=0
            fn check(local:bool):bool {{
                const a=[{flags}]
                for i in 0..257 {{
                    if a[i*3]!=odd(i) {{return false}}
                    if a[i*3+1]!=local {{return false}}
                    if a[i*3+2] {{return false}}
                }}
                return true
            }}
            fn mark(n:i32):bool {{print(n);return odd(n)}}
            fn fail(local:bool):bool {{
                errdefer print(42)
                const a=[{flags},mark(7),odd(1%0),mark(9)]
                return a[0]
            }}
            print(check(true),check(false))
            print(fail(true))
            "#
        ),
    );
    let result = p.backends();
    assert_eq!(result.stdout, b"true true\n7\n42\n");
    failure(result, "remainder by zero");
}

#[test]
fn computed_arrays_keep_results_and_recycle_argument_slots() {
    let p = Project::new("jx-computed-array");
    let calls = vec!["id(1)"; 2050].join(",");
    p.write(
        "main.jx",
        &format!("fn id(n:i32):i32 => n\nconst a:i32[]=[{calls}]\nprint(a.length,a[2049])"),
    );
    compare(&p, b"2050 1\n");

    // The results alone exceed a 64 KiB frame. Check every element,
    // including the incomplete final batch, after the last call.
    let p = Project::new("jx-reused-arguments");
    let calls = (0..16_385)
        .map(|i| format!("id({i})"))
        .collect::<Vec<_>>()
        .join(",");
    p.write(
        "main.jx",
        &format!(
            "fn id(n:i32):i32 => n\nconst a=[{calls}]\n\
             for i in 0..16385 {{if a[i]!=i {{print(i)}}}}\nprint(a.length)"
        ),
    );
    assert_eq!(success(p.jx(&["main.jx"])), "16385\n");
    success(compile(&p));
    assert_eq!(success(p.app()), "16385\n");
}

#[test]
fn nested_array_temporaries_preserve_outer_values_across_branches() {
    let p = Project::new("jx-array-temps");
    p.write(
        "main.jx",
        r#"
        fn id(n:i32):i32 => n
        fn combine(x:i32,row:[i32;2]):i32 => x*100+row[0]*10+row[1]
        fn show(n:i32):i32 {
            const a=[n,combine(id(n+1),[id(n+2),id(n+3)]),n>0 ? id(n+4) : id(0)]
            const b=[id(n+5),id(n+6),n]
            print(a,b)
            return n
        }
        print(show(0),show(1))
    "#,
    );
    compare(&p, b"[0, 123, 0] [5, 6, 0]\n[1, 234, 5] [6, 7, 1]\n0 1\n");
}

#[test]
fn large_literal_arrays_do_not_consume_one_frame_slot_per_constant() {
    let p = Project::new("jx-large-literal");
    let ones = vec!["1"; 4097].join(",");
    let sequence = (-2048..=2048)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(",");
    p.write(
        "main.jx",
        &format!(
            r#"
            const a:i32[]=[{ones}]
            const alias=a
            const fixed=[{sequence}]
            print(a.length,a[0],a[4096],fixed.length,fixed[0],fixed[2048],fixed[4096])
            for i in 4097..8193 {{a.push(i)}}
            a[4096]=42
            print(alias.length,alias[4096],alias[4097],alias[8192])
            "#
        ),
    );
    compare(&p, b"4097 1 1 4097 -2048 0 2048\n8193 42 4097 8192\n");
}

#[test]
fn literal_runs_preserve_order_fresh_storage_and_owned_text() {
    let p = Project::new("jx-literal-runs");
    p.write(
        "main.jx",
        r#"
        fn tag(n:i32):i32 {print(n);return n}
        fn build():i32[] {return [0,1,2,3,4,tag(5),-6,-7,-8,-9,-10,tag(11),12]}
        const a=build()
        const b=build()
        a[0]=42
        print(a[0],b[0],a[5],a[10],a[11],a[12])
        const t="🙂"
        let s=["a","b","c","d","e",t+t,"f","g","h","i","j"]
        s[0]=s[5]
        s[5]="ok"
        print(s)
        print([false,true,false,true,true,false])
    "#,
    );
    compare(
        &p,
        "5\n11\n5\n11\n42 0 5 -10 11 12\n[🙂🙂, b, c, d, e, ok, f, g, h, i, j]\n[false, true, false, true, true, false]\n".as_bytes(),
    );
}

#[test]
fn sequential_calls_reuse_frame_slots_after_each_assignment() {
    let p = Project::new("jx-sequential-calls");
    // Each statement computes at least three values, but only x survives
    // until the next statement. Together they exceed 16,384 virtual slots.
    let steps = "x=inc(x)+1\n".repeat(6000);
    p.write(
        "main.jx",
        &format!(
            "fn inc(n:i32):i32 => n+1\nfn run():i32 {{\nlet x=1\n{steps}return x\n}}\nprint(run())"
        ),
    );
    assert_eq!(success(p.jx(&["main.jx"])), "12001\n");
    success(compile(&p));
    assert_eq!(success(p.app()), "12001\n");
}

#[test]
fn reused_slots_preserve_loop_values_and_deferred_arguments() {
    let p = Project::new("jx-loop-slots");
    let source = r#"
        fn advance(x:f64,step:i32):f64 => x+step*0.25
        fn trace(label:string,n:i32,x:f64):i32 {
            print(label,n,x==n*0.25)
            return n
        }
        fn run(start:i32):i32 {
            const bias=start+1
            let n=start
            let x=start*0.25
            for i in 0..3 {
                defer trace("round"+String(i),n,x)
                for j in 0..4 {
                    const step=bias+i+j
                    if j%2==0 {
                        n+=step
                        x=advance(x,step)
                        continue
                    }
                    x=advance(x,-1)
                    n--
                }
                if x!=n*0.25 {return -1}
            }
            return n
        }
        print(run(1))
    "#;
    let expected = "round0 1 true\nround1 5 true\nround2 11 true\n19\n";
    // Rust strict AOT only accepts the integer variant of this call graph.
    p.write(
        "main.jx",
        &source.replace("f64", "i32").replace("0.25", "2"),
    );
    assert_eq!(success(p.backends()), expected);
    assert_eq!(success(p.run(source)), expected);
    success(compile(&p));
    assert_eq!(success(p.app()), expected);
}

#[test]
fn standalone_frames_and_modules_exceed_256_functions_slots_packs_and_params() {
    let p = Project::new("jx-beyond-256");
    let mut fns = String::new();
    for i in 0..260 {
        fns.push_str(&format!("fn f{i}():i32 => {i}\n"));
    }
    let mut locals = String::from("fn big(n:i32, x:i32):i32 {\n");
    for i in 0..260 {
        locals.push_str(&format!("  let v{i}:i32 = x + {i}\n"));
    }
    locals.push_str("  return n == 0 ? v259 : big(n - 1, v0 + 1)\n}\n");
    let params = (0..260)
        .map(|i| format!("a{i}:i32"))
        .collect::<Vec<_>>()
        .join(",");
    let call_args = (0..260)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let pack260 = (0..260)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let pack1100 = (0..1100)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(",");
    p.write(
        "main.jx",
        &format!(
            "{fns}{locals}\
             fn p260({params}):i32 => a0 + a127 + a259\n\
             const fixed = [{pack260}]\n\
             const dyn_arr:i32[] = [{pack1100}]\n\
             dyn_arr.push(9999)\n\
             print(f259(), big(5, 1), p260({call_args}), fixed[259], dyn_arr.length, dyn_arr[1100])\n"
        ),
    );
    assert_eq!(success(p.backends()), "259 265 386 259 1101 9999\n");
}

#[test]
fn unsupported_allocations_are_never_reused_or_reinterpreted() {
    check_inferred_elf(
        "jx-array-reassigned",
        "let outer=[1]\nconst before=outer\n\
         for i in 0..2 {const next=[i,i];outer=next}\nprint(outer,before)",
        "[1, 1] [1]\n",
    );
    let p = Project::new("jx-array-fixed-reassignment");
    let source = "let outer:[i32;1]=[1];for i in 0..2 {const next=[i,i];outer=next}";
    let reason = "expected array of length 1, got 2";
    failure(p.run(source), reason);
    failure(isolated(&p, &["build", "main.jx", "-o", "app"]), reason);
    assert!(!p.0.join("app").exists());

    for source in [
        "const a:i32[]=[]\na.push(true)",
        "const a=[1,2]; a.push(3)",
        "const a:[i32;2]=[1]",
        "fn f(n:i32):[i32;2] {const a=[n];return a}\nprint(f(0)[0])",
        "fn get(a:[i32;1]):i32=>a[0]\nfn f():i32 {const a=[5,6];return get(a)}\nprint(f())",
        "const a:i32[]=[]\na.push(a)",
        "const s:string=\"x\"\ns[0]='y'",
        "const a=['a','b']; a[0]=2",
        "const a=['a','b']; a[0]-='b'",
        "const a=['a','b']; a[0]=a",
        "print('x'+42)",
    ] {
        let p = Project::new("jx-unsupported-storage");
        p.write("main.jx", source);
        failure(compile(&p), "");
        assert!(!p.0.join("app").exists());
    }
}
