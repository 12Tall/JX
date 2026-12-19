use super::*;
use std::fmt::Write;

fn literal(value: &str) -> String {
    let expr = match value {
        "nan" => "0.0/0.0",
        "inf" => "1.0/0.0",
        "-inf" => "-1.0/0.0",
        other => other,
    };
    format!("f64({expr})")
}

#[test]
fn mpfr_edges_match_in_all_backends() {
    let p = Project::new("elementary-reference");
    let mut source = String::from(
        "import {sin,cos,tan,asin,acos,atan,atan2,exp,exp2,expm1,ln,log,log2,log10,log1p,isNegativeZero} from 'std.math'\n",
    );
    let rows: Vec<_> = include_str!("../fixtures/elementary.tsv").lines().collect();
    for (group, chunk) in rows.chunks(24).enumerate() {
        writeln!(source, "fn cases{group}():i32 {{").unwrap();
        for (i, row) in chunk.iter().enumerate() {
            let mut fields = row.split('\t');
            let name = fields.next().unwrap();
            let mut args = literal(fields.next().unwrap());
            let second = fields.next().unwrap();
            if second != "-" {
                write!(args, ",{}", literal(second)).unwrap();
            }
            writeln!(
                source,
                "const z{i} = {name}({args})\nprint(z{i}, isNegativeZero(z{i}))"
            )
            .unwrap();
        }
        writeln!(source, "return 0\n}}\ncases{group}()").unwrap();
    }
    p.write("main.jx", &source);
    let output = success(p.backends());
    assert_eq!(output.lines().count(), rows.len());
    for (line, row) in output.lines().zip(rows) {
        let (value, sign) = line.split_once(' ').unwrap();
        let mut actual = value.parse::<f64>().unwrap();
        if sign.parse::<bool>().unwrap() {
            assert_eq!(actual, 0.0, "{row}");
            actual = -0.0;
        }
        let bits = row.rsplit_once('\t').unwrap().1;
        if bits == "nan" {
            assert!(actual.is_nan(), "{row}: {line}");
            continue;
        }
        let expected = f64::from_bits(u64::from_str_radix(bits, 16).unwrap());
        if expected == 0.0 || !expected.is_finite() {
            assert_eq!(actual.to_bits(), expected.to_bits(), "{row}: {line}");
        } else {
            assert!(
                actual.is_finite() && actual.to_bits().abs_diff(expected.to_bits()) <= 1,
                "{row}: {line} vs {expected}"
            );
        }
    }
}

#[test]
fn example_preserves_tiny_changes() {
    let p = Project::new("elementary-example");
    p.write("main.jx", include_str!("../../examples/elementary.jx"));
    let expected = "1.5707963267948966 1 1\n0.00000000000000000001\n10 1024\n";
    assert_eq!(success(p.backends()), expected);
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    for flag in ["--jit", "--jit-hot=2"] {
        assert_eq!(success(p.jx(&["run", "main.jx", flag])), expected);
    }
}

#[test]
fn aliases_evaluate_arguments_once_in_order() {
    let p = Project::new("elementary-order");
    p.write(
        "main.jx",
        r#"
        import {atan2 as direction, sin as sine, exp, log, ln} from "std.math"
        fn sin(x:i32):i32 => x + 1
        fn mark(x:i32):i32 { print(x); return x }
        defer print("end")
        defer direction(mark(2), mark(3))
        print(direction(mark(0), mark(-1)))
        print(sin(0), sine(0), exp(log(1)), ln(f64(i64(1))))
    "#,
    );
    assert_eq!(
        success(p.backends()),
        "2\n3\n0\n-1\n3.141592653589793\n1 0 1 0\nend\n"
    );
}

#[test]
fn signatures_reject_implicit_wide_integers_and_wrong_arity() {
    let p = Project::new("elementary-types");
    for (expr, message) in [
        ("s()", "sin expects one argument"),
        ("atan2(1)", "atan2 expects two arguments"),
        ("atan2(1,2,3)", "atan2 expects two arguments"),
        ("s(x: 1)", "sin does not accept named arguments"),
        ("s(i64(4))", "i64 and f64 require an explicit conversion"),
        (
            "atan2(1,i64(4))",
            "i64 and f64 require an explicit conversion",
        ),
    ] {
        let source = format!("import {{sin as s, atan2}} from 'std.math'\nprint({expr})");
        failure(p.run(&source), message);
        p.rejects_build(message);
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        failure(machine::compile(&p), message);
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn elf_links_one_copy_only_when_called() {
    let p = Project::new("elementary-link");
    let marker = [
        0xc0, 0xdd, 0x34, 0xf5, 0xd1, 0x57, 0x27, 0xfc, 0x29, 0x15, 0x44, 0x4e, 0x6e, 0x83, 0xf9,
        0xa2,
    ];
    for (expr, copies) in [("1", 0), ("sin(0), cos(0), sin(1)", 1)] {
        p.write(
            "main.jx",
            &format!("import {{sin,cos}} from 'std.math'\nprint({expr})"),
        );
        success(machine::compile(&p));
        let path = p.0.join("app");
        let image = fs::read(&path).unwrap();
        assert_eq!(
            image.windows(marker.len()).filter(|w| *w == marker).count(),
            copies
        );
        success(p.app());
        fs::remove_file(path).unwrap();
    }
}
