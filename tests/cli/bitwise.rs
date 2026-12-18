use super::{Project, failure, success};

#[test]
fn integer_literals_and_bitwise_operators_agree_in_vm_and_native() {
    let p = Project::new("bits");
    p.write(
        "main.jx",
        r#"
        print(0b1010, 0O755, 0xFF_FF, 1_000_000, -2_147_483_648);
        print(0XFFFF_FFFF, 0x8000_0000, 0o37_777_777_777, 0B1010_1010);
        print(5 & 3, 5 | 3, 5 ^ 3, ~5, 5 << 3, -8 >> 1, -8 >>> 1);
        print(1 << 31, 0x8000_0000 << 1, -1 >> 31, -1 >>> 31, -1 >>> 0);
        print(1 | 2 ^ 3 & 1, 1 << 1 + 2, 32 >> 1 >> 2, ~1 & 7, 1 << 2 < 5);
        print(`bits: ${0xF0 | 0b1010}`, (0b110 & 2) != 0 ? 7 : 8);
        fn mask(n: i32, flags: i32 = 0xFF): i32 { return n & flags; }
        print(mask(0x1234), mask(-1, 0x0F));
    "#,
    );
    assert_eq!(
        success(p.both()),
        concat!(
            "10 493 65535 1000000 -2147483648\n",
            "-1 -2147483648 -1 170\n",
            "1 7 6 -6 40 -4 2147483644\n",
            "-2147483648 0 -1 1 -1\n",
            "3 8 4 6 true\n",
            "bits: 250 7\n52 15\n"
        )
    );
}

#[test]
fn compound_bitwise_writes_capture_each_target_and_old_value_once() {
    let p = Project::new("bits-write");
    p.write(
        "main.jx",
        r#"
        let n = 15;
        n &= 0b1010; n |= 1; n ^= 3; n <<= 2; n >>= 1; n >>>= 2;
        print(n);
        struct Cell { bits: i32 }
        const cell = Cell { bits: -8 };
        const values: i32[] = [5];
        let trace = 0;
        fn target(): i32[] { trace = trace * 10 + 1; return values; }
        fn index(): i32 { trace = trace * 10 + 2; return 0; }
        fn receiver(): Cell { trace = trace * 10 + 4; return cell; }
        fn rhs(): i32 {
            trace = trace * 10 + 3;
            cell.bits = 100;
            values[0] = 200;
            return 1;
        }
        target()[index()] ^= rhs();
        print(trace, values[0]);
        cell.bits = -8;
        receiver().bits >>>= rhs();
        print(trace, cell.bits);
        for (let bit = 1; bit < 8; bit <<= 1) { print(bit); }
    "#,
    );
    assert_eq!(success(p.both()), "4\n123 4\n12343 2147483644\n1\n2\n4\n");
    assert_eq!(
        success(p.run("const o = { flags: 0b101 }; o.flags |= 2; print(o.flags);")),
        "7\n"
    );
}

#[test]
fn shifts_check_counts_only_when_executed_and_preserve_evaluation_order() {
    let p = Project::new("bits-counts");
    for (op, n) in [("<<", "-1"), (">>", "32"), (">>>", "2147483647")] {
        p.write(
            "main.jx",
            &format!(
                "fn left(): i32 {{ print('left'); return 1; }}\n\
             fn right(): i32 {{ print('right'); return {n}; }}\n\
             print(true ? 7 : 1 {op} 32);\n\
             print(left() {op} right());"
            ),
        );
        let out = p.both();
        assert_eq!(out.stdout, b"7\nleft\nright\n");
        failure(out, "main.jx:4:14: shift count must be in 0..31");
    }
    for (target, col) in [("n", 3), ("a[0]", 6), ("s.bits", 8)] {
        p.write("main.jx", &format!(
            "struct S {{ bits: i32 }} let n = 1; const a = [1]; const s = S {{ bits: 1 }};\n{target} >>>= 32;"
        ));
        failure(
            p.both(),
            &format!("main.jx:2:{col}: shift count must be in 0..31"),
        );
    }
}

#[test]
fn bitwise_accepts_only_integers_and_equality_binds_tighter() {
    let p = Project::new("bits-types");
    let message = "bitwise operators require integer operands";
    for expr in [
        "~true",
        "false ^ true",
        "1 | '2'",
        "1 & 2 == 0",
        "1 << false",
        "[] >>> 1",
    ] {
        let source = format!("print({expr});");
        failure(p.run(&source), message);
        p.rejects_build(if expr.starts_with("[]") {
            "empty array literal"
        } else {
            message
        });
    }
    for expr in [
        "~1.0",
        "1 & 2.0",
        "(4 / 2) >> 1",
        "1 >>> 0.0",
        "undefined | 0",
    ] {
        failure(p.run(&format!("print({expr});")), message);
    }
    assert_eq!(
        success(p.run("print(1_2.3_4e+0_2, 1e1_0);")),
        "1234 10000000000\n"
    );
}

#[test]
fn invalid_radix_and_separator_syntax_never_executes_or_publishes_output() {
    let p = Project::new("bits-literals");
    for literal in [
        "0x",
        "0B",
        "0o8",
        "0b102",
        "0x1G",
        "0x_1",
        "0xA__B",
        "0b1_",
        "0o7_8",
        "1__2",
        "2_",
        "1_.0",
        "1._0",
        "2_e1",
        "2e_1",
        "2e+_1",
        "2e1_",
        "0x1_0000_0000",
        "0o40_000_000_000",
        "0b1_00000000_00000000_00000000_00000000",
        "9_223_372_036_854_775_808",
    ] {
        let out = p.run(&format!("print('not executed');\nprint({literal});"));
        assert!(out.stdout.is_empty(), "{literal}");
        failure(out, "main.jx:2:");
        p.rejects_build("main.jx:2:");
    }
}
