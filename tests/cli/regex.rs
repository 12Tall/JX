//! Public regex contracts on the VM and standalone Linux x86-64 backend.
use super::*;

const IMPORT: &str =
    "import {compile, test, find, findAll, replace, replaceAll} from 'std.regex'\n";

#[test]
fn example_reuses_compiled_patterns_with_scalar_spans() {
    let p = Project::new("regex-example");
    p.write("main.jx", include_str!("../../examples/regex.jx"));
    let expected = "4 9 JX-42\nJX 42 [7, 9]\ntrue 2\n发车🚆 JX#42 和 RX#7\n";
    success(p.jx(&["check", "main.jx"]));
    success(p.jx(&["fmt", "main.jx", "--write"]));
    for flag in [None, Some("--jit"), Some("--jit-hot=2")] {
        let mut args = vec!["run", "main.jx"];
        args.extend(flag);
        assert_eq!(success(p.jx(&args)), expected);
    }
    failure(
        p.jx(&["build", "main.jx", "--backend=rust", "-o", "app"]),
        "std.regex requires the VM",
    );
    assert!(!p.0.join("app").exists());
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        success(p.jx(&["build", "main.jx", "-o", "app"]));
        fs::remove_file(p.0.join("main.jx")).unwrap();
        assert_eq!(success(p.app()), expected);
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn standalone_regex_aliases_reuse_patterns_but_return_fresh_captures() {
    let p = Project::new("regex-standalone");
    let source = r#"import {compile as pattern, find as first, findAll, replace, replaceAll, test} from "std.regex"
import {find as indexOf} from "std.string"
const re = pattern("(a)?(😀+)")
const alias = re
print(re, re == alias, re == pattern("(a)?(😀+)"))
const hits = findAll(alias,"中😀a😀😀")
print(hits.length, hits[0].groups, hits[0].spans, hits[1].text, hits[1].spans[2])
const groups = hits[0].groups
groups[2] = "edited"
hits[0].spans[2][0] = 42
const fresh = first(re,"中😀")
print(hits[0].groups[2], fresh.groups[2], fresh.spans[2], first(re,"x") == null)
print(indexOf("中😀","😀"), replace(re,"中😀a😀","<$1:$2>"), replaceAll("","中😀","|"))
try { errdefer print("cleanup"); print(pattern("😀)")) } catch (e) { print(e) }
try { print(replace("z","a","$1")) } catch (e) { print(e) }
try { print(first("[x","")) } catch (e) { print(e) }
print(test(alias,"a😀"), first(alias,"a😀").groups)
"#;
    p.write("main.jx", source);
    let expected = concat!(
        "<regex> true false\n",
        "2 [😀, null, 😀] [[1, 2], null, [1, 2]] a😀😀 [3, 5]\n",
        "edited 😀 [1, 2] true\n1 中<:😀>a😀 |中|😀|\ncleanup\n",
        "invalid regex at scalar 1: unmatched ')'\n",
        "invalid regex replacement group\n",
        "invalid regex at scalar 2: unclosed character class\n",
        "true [a😀, a, 😀]\n",
    );
    check_elf_only(&p.0, "main.jx", expected, "regex");
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn standalone_pattern_error_keeps_call_position_and_runs_cleanup() {
    let p = Project::new("regex-standalone-error");
    let vm = p.run(
        r#"import {compile as pattern} from "std.regex"
defer print("done")
errdefer print("failed")
print(pattern("😀)"))
"#,
    );
    success(machine::compile(&p));
    fs::remove_file(p.0.join("main.jx")).unwrap();
    for out in [vm, p.app()] {
        file_tools::expect(
            out,
            1,
            "failed\ndone\n",
            "main.jx:4:7: invalid regex at scalar 1: unmatched ')'\n",
        );
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn standalone_capture_outlives_its_page_neighbors_and_pattern() {
    let p = Project::new("regex-live-capture");
    p.write(
        "main.jx",
        r#"import {compile, test, findAll} from "std.regex"
import {sum} from "std.numeric"
import {deepEqual} from "std.compare"
fn keep(s:string) {
    const hits=findAll(compile("(a)?(😀)"),s)
    return hits[hits.length-1].spans[2]
}
fn scalar():f64 {
    const re=compile("a+")
    return test(re,"aa") ? 3.25 : -1.5
}
let text="a😀"
for i in 0..10 {text+=text}
const saved=keep(text)
const original=compile("😀")
const box={pattern:original}
for i in 0..4096 {scalar()}
for i in 0..3 {keep(text)}
print(saved,sum(saved),scalar(),test(box.pattern,text))
print(deepEqual(original,box.pattern),deepEqual(original,compile("😀")))
try {print(JSON.stringify(box))} catch(e) {print(e)}
print(test(original,"😀"))
"#,
    );
    let expected =
        "[2047, 2048] 4095 3.25 true\ntrue false\nJSON.stringify unsupported value\ntrue\n";
    assert_eq!(success(p.jx(&["run", "main.jx"])), expected);
    success(machine::compile(&p));
    // One page per field or retaining the compiled buffers beyond the last
    // reference exhausts this budget. A lone slice must keep its own page.
    let out = Command::new("bash")
        .current_dir(&p.0)
        .env_clear()
        .args(["-c", "ulimit -v 65536 && exec ./app"])
        .output()
        .unwrap();
    assert_eq!(success(out), expected);
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn standalone_iterates_matches_and_spectrum_values() {
    let p = Project::new("regex-numeric-iteration");
    p.write(
        "main.jx",
        r#"import {findAll} from "std.regex"
import {mean,fft} from "std.numeric"
const hits = findAll("[A-Z]+-[0-9]+","🚆 JX-42 和 RX-7")
const lengths:i32[]=[]
for hit,i in hits {
    lengths.push(hit.end - hit.start)
    print(i,hit.start,hit.text)
}
print(mean(lengths))
for x in fft([1,0],[0,0]).real {print(x)}
try {for item in hits[0] {print(item)}} catch(e) {print(e)}
"#,
    );
    check_elf_only(
        &p.0,
        "main.jx",
        "0 2 JX-42\n1 10 RX-7\n4.5\n1\n1\nfor in expects an array, string or i32 range\n",
        "mixed-library",
    );
}

#[test]
fn alternation_captures_and_nonparticipation_preserve_priority() {
    let p = Project::new("regex-captures");
    let src = r#"
import {compile as pattern, find as first, findAll, test} from "std.regex"
const re = pattern("(a)?(😀+)")
const alias = re
print(re, re == alias, re == pattern("(a)?(😀+)"))
const matches = findAll(alias,"中😀a😀😀")
print(JSON.stringify(matches))
matches[0].groups[2] = "edited"
print(first(re,"😀").groups[2], test(re,"😀"),first(re,"aa")==null,findAll(re,"").length)
print(first("(ab|a)+b","aab").groups,first("a|ab","ab").text)
print(first("(a(b)?)+","aba").groups,first("(a)()","a").spans[2])
print(first("a+?", "aaa").text, first("a{2,3}", "aaaa").text, first("a{2,}?","aaa").text)
"#;
    assert_eq!(
        success(p.run(src)),
        concat!(
            "<regex> true false\n",
            r#"[{"start":1,"end":2,"text":"😀","groups":["😀",null,"😀"],"spans":[[1,2],null,[1,2]]},"#,
            r#"{"start":2,"end":5,"text":"a😀😀","groups":["a😀😀","a","😀😀"],"spans":[[2,5],[2,3],[3,5]]}]"#,
            "\n😀 true true 0\n[aab, a] a\n[aba, a, b] [1, 1]\na aaa aa\n"
        )
    );
}

#[test]
fn classes_anchors_and_escapes_observe_scalar_boundaries() {
    let p = Project::new("regex-classes");
    let src = r#"
print(test("^[^0-9\\s]+$","猫🐈"),test("^[^0-9\\s]+$","猫　"))
print(test("^\\w+\\b","x_1:"),test("\\B中","😀中"),test("\\w","中"))
print(test("^\\d{2,}$","42"),test("^\\d{2,}$","４２"))
print(test("^\\D\\S\\W$","中a!"),test("[😀-🙏]","😁"))
print(test("^.$","🚆"),test("^.$","\n"),test("^x$","x\n"))
print(test("^\\[\\+\\]$","[+]"),test("^[a-]+$","-aa"),test("\\t\\n","\t\n"))
print(find("e.","xé").end,find("^(?:ab|xy){2}$","abxy").groups.length)
"#;
    assert_eq!(
        success(p.run(&format!("{IMPORT}{src}"))),
        "true false\ntrue true false\ntrue false\ntrue true\ntrue false false\ntrue true true\n3 1\n"
    );
}

#[test]
fn empty_matches_advance_without_losing_replacement_text() {
    let p = Project::new("regex-replace");
    let src = r##"
print(replaceAll("", "甲😀", "|"),replaceAll("^|$", "甲😀", "|"),findAll("", "").length)
print(findAll("a*","aab").length,replaceAll("a*","aab","#"))
print(replaceAll("(a?)*","aa!","<$1>"))
print(replaceAll("([A-Z])(\\d)?","R Q9","$$($&,$0,$1,$2)"))
print(replace("a","aba","X"),replaceAll("a","aba","X"),replaceAll("q","aba","X"))
print(replaceAll("a.*z|a","aaaa","-"), replaceAll("a*?","a","X"))
"##;
    assert_eq!(
        success(p.run(&format!("{IMPORT}{src}"))),
        "|甲|😀| |甲😀| 1\n3 ##b#\n<a><>!<>\n$(R,R,R,) $(Q9,Q9,Q,9)\nXba XbX aba\n---- XaX\n"
    );
}

#[test]
fn invalid_patterns_and_references_are_distinct_from_misses() {
    let p = Project::new("regex-errors");
    for (expr, reason) in [
        ("compile('😀)')", "invalid regex at scalar 1: unmatched"),
        ("compile('(')", "unclosed group"),
        ("find('[x','')", "unclosed character class"),
        ("test('[z-a]','a')", "reversed character range"),
        ("compile('[]')", "empty character class"),
        (
            "compile('a**')",
            "invalid regex at scalar 2: quantifier without atom",
        ),
        ("compile('a{3,2}')", "invalid repeat bounds"),
        ("compile('a{,2}')", "expected repeat count"),
        ("compile('(?=x)')", "unsupported group prefix"),
        (r"compile('(a)\\1')", "unsupported escape"),
        (r"compile('x\\')", "trailing escape"),
        ("replace('z','a','$1')", "invalid regex replacement group"),
        ("replaceAll('z','a','$')", "invalid regex replacement"),
        ("test(42,'a')", "regex or string pattern"),
        ("find('a',true)", "string input"),
        ("replace('a','b',null)", "string replacement"),
        ("compile(42)", "string pattern"),
        ("find('x')", "expects two arguments"),
        ("test(x:1,y:2)", "does not accept named arguments"),
    ] {
        let out = p.run(&format!("{IMPORT}defer print(7)\n{expr}"));
        assert_eq!(out.stdout, b"7\n", "{expr}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).starts_with("main.jx:3:1:"),
            "{expr}: {out:?}"
        );
        failure(out, reason);
    }
}

#[test]
fn compilation_and_output_budgets_fail_before_publication() {
    let p = Project::new("regex-limits");
    for (pattern, reason) in [
        ("中".repeat(4097), "pattern exceeds"),
        ("(?:".repeat(33), "group nesting"),
        ("()".repeat(17), "more than 16"),
        ("a{1001}".into(), "repeat count exceeds"),
        ("(?:a{1000}){5}".into(), "program exceeds"),
        ("(?:(?:){1000}){1000}".into(), "compilation work limit"),
    ] {
        failure(p.run(&format!("{IMPORT}compile('{pattern}')")), reason);
    }
    for (power, expr, reason) in [
        (12, "findAll('',s)", "match count"),
        (12, "replaceAll('',s,'x')", "match count"),
        (13, "replace('x',s,s)", "replacement exceeds"),
        (20, "test('a',s+'x')", "input exceeds"),
        (19, "find('((a+))',s)", "output exceeds"),
        (19, "replaceAll('a+',s,'$&$&$&')", "output exceeds"),
        (20, "test('a{40}',s)", "match work limit"),
        (19, "test('(a)*',s)", "trail limit"),
    ] {
        let out = p.run(&format!(
            "{IMPORT}let s='a'\nfor i in 0..{power} {{s+=s}}\nprint({expr})"
        ));
        assert!(out.stdout.is_empty(), "{expr}");
        failure(out, reason);
    }
    assert_eq!(
        success(p.run(&format!(
            "{IMPORT}let s='a'\nfor i in 0..12 {{s+=s}}\nprint(findAll('a',s).length)"
        ))),
        "4096\n"
    );
}

#[test]
fn long_overlapping_failures_terminate_and_leave_the_program_reusable() {
    let p = Project::new("regex-long");
    let src = r#"
const pattern = compile("^(a|aa)+$")
let s = "a"
for i in 0..17 { s += s }
print(test(pattern,s+"b"),test("(a+)+$",s+"b"),test(pattern,s))
print(find("😀",s+"😀").start)
"#;
    assert_eq!(
        success(p.run(&format!("{IMPORT}{src}"))),
        "false false true\n131072\n"
    );
}
