use super::*;

fn boundary(p: &Project) -> String {
    let out = success(p.jx(&["check", "main.jx", "--explain"]));
    let start = out.find("Trust boundary").expect("trust boundary section");
    out[start..].to_string()
}

#[test]
fn check_lists_raw_borrows_and_service_calls_and_marks_pure_modules() {
    let p = Project::new("trust-source");
    p.write("pure.jx", "export fn twice(x: i32): i32 => x * 2\n");
    p.write("helpers.jx", "export fn add(p, n: i32) { raw p[0] += n }\n");
    p.write(
        "main.jx",
        r#"import { readText } from "std.fs"
import { getEnv as env } from "std.os"
import { unixMillis } from "std.time"
import { panel, openScreen } from "std.tui"
import { add } from "./helpers"
import { twice } from "./pure"

fn local() {
    const readText = (p: string) => p
    return readText("x")
}
fn load(): string {
    const text, err = readText("in.txt", 64)
    return err ?? "read"
}

const a: i32[] = [1, 2, 3, 4]
{
    const left = &a[0..2]
    const right = &a[2..4]
    const saved = raw left[0]
    raw left[0] = raw right[0]
    raw right[0] = saved
}
add(&a[1], 5)
const t = unixMillis()
const home, missing = env("HOME")
const box = panel("t", "b", 10, 3, false)
print(a, twice(3), local())
if false { openScreen(false) }
"#,
    );
    let out = boundary(&p);
    let lines: Vec<_> = out.lines().collect();
    let tail = |file: &str| {
        lines
            .iter()
            .filter(|l| l.contains(file))
            .map(|l| l.split_once(file).unwrap().1)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        tail("helpers.jx"),
        [
            ":1:32: add: raw write of 'p' through a borrowed parameter; the caller supplies the place",
            ": trust boundary: raw access",
        ],
        "{out}"
    );
    assert_eq!(tail("pure.jx"), [": trust boundary: pure JX"], "{out}");
    assert_eq!(
        tail("main.jx"),
        [
            ":13:23: load: calls readText from std.fs (file system)",
            ":21:23: <module>: raw read of 'left' through the borrow of a range of 'a' at 19:18",
            ":22:9: <module>: raw write of 'left' through the borrow of a range of 'a' at 19:18",
            ":22:23: <module>: raw read of 'right' through the borrow of a range of 'a' at 20:19",
            ":23:9: <module>: raw write of 'right' through the borrow of a range of 'a' at 20:19",
            ":26:11: <module>: calls unixMillis from std.time (clock)",
            ":27:23: <module>: calls getEnv from std.os (environment)",
            ":30:12: <module>: calls openScreen from std.tui (terminal)",
            ": trust boundary: clock, environment, file system, raw access, terminal",
        ],
        "{out}"
    );
    // Standard modules are part of the runtime and never listed themselves.
    assert!(
        !out.contains("std.fs:") && !out.contains("std.time:"),
        "{out}"
    );
    // The plain summary is unchanged without --explain.
    let plain = success(p.jx(&["check", "main.jx"]));
    assert!(!plain.contains("trust boundary"), "{plain}");
}

#[test]
fn trust_boundary_names_element_and_field_borrows() {
    let p = Project::new("trust-places");
    p.write(
        "main.jx",
        "struct Point { x: i32, y: i32 }\nfn bump(a: i32[], q: Point) {\n    const first = &a[0]\n    const x = &q.x\n    raw first[0] += 1\n    raw x[0] = raw first[0]\n}\nconst p = Point { x: 1, y: 2 }\nconst values: i32[] = [5]\nbump(values, p)\nprint(values, p.x)\n",
    );
    let out = boundary(&p);
    for line in [
        "main.jx:5:9: bump: raw write of 'first' through the borrow of an element of 'a' at 3:19",
        "main.jx:6:9: bump: raw write of 'x' through the borrow of field 'x' of 'q' at 4:15",
        "main.jx:6:20: bump: raw read of 'first' through the borrow of an element of 'a' at 3:19",
        "main.jx: trust boundary: raw access",
    ] {
        assert!(out.contains(line), "missing {line}\n{out}");
    }
    assert_eq!(success(p.jx(&["run", "main.jx"])), "[6] 6\n");
}
