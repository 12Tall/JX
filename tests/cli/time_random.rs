//! The VM and both standalone backends must agree on the same public API.
use super::file_tools::{compare, expect};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[test]
fn utc_covers_negative_millis_leap_centuries_and_year_limits() {
    let source = r#"
import {formatUtc as utc} from "std.time"
print(utc(-62135596800001) == "", utc(253402300800000) == "")
print(utc(-62135596800000))
print(utc(-2203891200001), utc(-2203891200000))
print(utc(-1), utc(0), utc(1))
print(utc(951782400000), utc(978307199999), utc(978307200000))
print(utc(1709210096789))
print(utc(4107542399999), utc(4107542400000))
print(utc(13574563200000))
print(utc(253402300799999))
"#;
    compare("time-utc", source, false, |_, mut cmd| {
        expect(
            cmd.output().unwrap(),
            0,
            "true true
0001-01-01T00:00:00.000Z
1900-02-28T23:59:59.999Z 1900-03-01T00:00:00.000Z
1969-12-31T23:59:59.999Z 1970-01-01T00:00:00.000Z 1970-01-01T00:00:00.001Z
2000-02-29T00:00:00.000Z 2000-12-31T23:59:59.999Z 2001-01-01T00:00:00.000Z
2024-02-29T12:34:56.789Z
2100-02-28T23:59:59.999Z 2100-03-01T00:00:00.000Z
2400-02-29T00:00:00.000Z
9999-12-31T23:59:59.999Z
",
            "",
        );
    });
}

#[test]
fn version_one_interleaved_seed_vectors_and_fraction() {
    let source = r#"
import {RandomV1 as Stream} from "std.random"
const a = Stream(0)
const b = Stream(1)
const c = Stream(-1)
for i in 0..6 { print(a.nextI32(), b.nextI32(), c.nextI32()) }
print(a.nextF64(), a.nextI32())
const replay = Stream(0)
for i in 0..6 { replay.nextI32() }
print(replay.nextF64(), replay.nextI32())
"#;
    compare("random-v1", source, false, |_, mut cmd| {
        expect(
            cmd.output().unwrap(),
            0,
            "-638953872 -638953871 638957168
504890837 504890836 -504890838
-1873192400 -1873192399 1873197616
-1873196997 -1873199053 1873195068
462149014 462149015 -460640882
-983347809 -983349865 979611039
0.623795023187995 -973890428
0.623795023187995 -973890428
",
            "",
        );
    });
}

#[test]
fn runtime_wall_clock_monotonic_intervals_and_os_random() {
    let source = r#"
import {unixMillis, monotonicNanos as tick} from "std.time"
import {secureI32} from "std.random"
print(unixMillis())
const start = tick()
let previous = start
for i in 0..16 {
    const value = secureI32()
    if (value ^ value) != 0 { print("invalid") }
    const current = tick()
    if current < previous { print("backwards") }
    previous = current
}
print(previous - start)
"#;
    compare("time-runtime", source, false, |_, mut cmd| {
        let now = || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis()
        };
        let before = now();
        let start = Instant::now();
        let out = cmd.output().unwrap();
        let elapsed = start.elapsed().as_nanos();
        let after = now();
        assert!(out.status.success(), "{out:?}");
        let mut lines = std::str::from_utf8(&out.stdout).unwrap().lines();
        let wall: u128 = lines.next().unwrap().parse().unwrap();
        let interval: u128 = lines.next().unwrap().parse().unwrap();
        assert!((before..=after).contains(&wall), "{before} {wall} {after}");
        assert!((1..=elapsed).contains(&interval), "{interval} {elapsed}");
        expect(out, 0, &format!("{wall}\n{interval}\n"), "");
    });
}

#[test]
fn unused_clock_and_random_imports_do_not_link_unrelated_code() {
    use super::{Project, success};
    let p = Project::new("time-unused");
    let imports = "import {unixMillis as now, monotonicNanos} from 'std.time'\nimport {secureI32} from 'std.random'\n";
    for target in ["x86_64-windows", "aarch64-linux", "aarch64-none-virt"] {
        let body = if target == "aarch64-none-virt" {
            "fn main(input:i32,initial:i32,zero:i32):i32 {return input+initial+zero}"
        } else {
            "print(42)"
        };
        p.write("main.jx", &format!("{imports}{body}"));
        success(p.jx(&[
            "build",
            "main.jx",
            "--backend=jx",
            &format!("--target={target}"),
            "-o",
            target,
        ]));
    }
    // Later imports must still find the JX definitions in each module.
    let source = format!(
        "{imports}import {{formatUtc}} from 'std.time'\nimport {{RandomV1}} from 'std.random'\nprint(formatUtc(0), RandomV1(42).nextI32())"
    );
    compare("time-reimport", &source, false, |_, mut cmd| {
        expect(
            cmd.output().unwrap(),
            0,
            "1970-01-01T00:00:00.000Z -638953894\n",
            "",
        );
    });
}
