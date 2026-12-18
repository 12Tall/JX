//! VM contracts for the packed sieve and its indexed integer operations.
use super::*;

#[test]
fn packed_sieve_matches_reference() {
    let p = Project::new("vm-sieve");
    let source = include_str!("../../examples/bench/sieve.jx");
    assert_eq!(success(p.run(source)), "6542 202288087 626121\n");
}

#[test]
fn indexed_operations_keep_first_error_and_destination() {
    let p = Project::new("vm-index-errors");
    for (statement, error) in [
        ("bits[0] = bits[-1] | 1", "3:18: index out of bounds"),
        ("bits[0] = bits[1] | 1", "3:17: index out of bounds"),
        ("bits[-1] = bits[0] | 1", "3:1: index out of bounds"),
        ("bits[0] = bits[0] + 1", "3:19: i32 overflow"),
        (
            "bits[0] = bits[0] << 32",
            "3:19: shift count must be in 0..31",
        ),
    ] {
        let out = p.run(&format!(
            "const bits: i32[] = [2147483647]\nerrdefer print(bits)\n{statement}\n"
        ));
        assert_eq!(out.stdout, b"[2147483647]\n", "{statement}");
        failure(out, &format!("main.jx:{error}"));
    }
}

#[test]
fn ordering_alternates_numeric_and_method_calls_at_one_site() {
    let p = Project::new("vm-ordering");
    // Keep earlier print arguments live as the same comparison site switches
    // between numeric ordering and a user-defined reverse ordering.
    let out = p.run(
        r#"class Rank(n: i32) {
    compareTo(other: i32): i32 { print("compare", n); return other - n }
}
fn before(x, y) => x < y
print("order", before(3, 5), before(Rank(3), 5), before(7, 5), before(Rank(7), 5))
errdefer print("cleanup")
print("unreachable", before(1, "bad"))"#,
    );
    assert_eq!(
        out.stdout,
        b"compare 3\ncompare 7\norder true false false true\ncleanup\n"
    );
    failure(out, "main.jx:4:22: expected a number");
}
