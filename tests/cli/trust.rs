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

fn report(p: &Project, args: &[&str]) -> String {
    let mut all = vec!["build", "main.jx", "-o", "app", "--trust-report=trust.json"];
    all.extend_from_slice(args);
    success(p.jx(&all));
    std::fs::read_to_string(p.0.join("trust.json")).unwrap()
}

#[test]
fn build_report_lists_linked_services_and_reads_dependencies_from_the_image() {
    let p = Project::new("trust-build");
    p.write(
        "main.jx",
        r#"import { readText } from "std.fs"
import { unixMillis } from "std.time"
import { openScreen, closeScreen, panel } from "std.tui"
const text, err = readText("missing.txt", 64)
print(err != null, unixMillis() > 0, panel("a", "b", 8, 3, false).length > 0)
if false { openScreen(false); closeScreen() }
"#,
    );
    assert_eq!(
        report(&p, &[]),
        r#"{
  "version": 1,
  "source": "main.jx",
  "platform": "x86_64-linux",
  "backend": "jx",
  "services": [
    {"name": "closeScreen", "boundary": "terminal"},
    {"name": "openScreen", "boundary": "terminal"},
    {"name": "readText", "boundary": "file system"},
    {"name": "unixMillis", "boundary": "clock"}
  ],
  "link": null,
  "dynamic": {
    "interpreter": null,
    "needed": [],
    "imports": []
  }
}
"#
    );
    assert_eq!(success(p.app()), "true true true\n");

    // Windows imports come from the PE import table; check them independently.
    std::fs::remove_file(p.0.join("app")).unwrap();
    std::fs::remove_file(p.0.join("trust.json")).unwrap();
    p.write("main.jx", "print(6 * 7)\n");
    let windows = report(&p, &["--backend=jx", "--target=x86_64-windows"]);
    assert!(
        windows.contains("\"platform\": \"x86_64-windows\""),
        "{windows}"
    );
    assert!(windows.contains("\"services\": [],"), "{windows}");
    assert!(
        windows.contains(r#""imports": [{"library": "KERNEL32.dll", "functions": ["GetStdHandle", "WriteFile", "ExitProcess"]}]"#),
        "{windows}"
    );
    let dump = success(
        Command::new("objdump")
            .args(["-p", "app"])
            .current_dir(&p.0)
            .output()
            .unwrap(),
    );
    // Binutils versions differ in columns; each entry ends with the name.
    let names: Vec<_> = dump
        .lines()
        .skip_while(|l| !l.contains("DLL Name: KERNEL32.dll"))
        .skip(2)
        .map_while(|l| l.split_whitespace().last())
        .collect();
    assert_eq!(
        names,
        ["GetStdHandle", "WriteFile", "ExitProcess"],
        "{dump}"
    );

    std::fs::remove_file(p.0.join("app")).unwrap();
    std::fs::remove_file(p.0.join("trust.json")).unwrap();
    let arm = report(&p, &["--backend=jx", "--target=aarch64-linux"]);
    assert!(
        arm.contains("\"platform\": \"aarch64-linux\"")
            && arm.contains("\"interpreter\": null,\n    \"needed\": [],\n    \"imports\": []"),
        "{arm}"
    );
}

#[test]
fn trust_report_failures_publish_nothing() {
    let p = Project::new("trust-failures");
    p.write("main.jx", "print(1)\n");
    let none = |p: &Project| !p.0.join("app").exists() && !p.0.join("trust.json").exists();
    for (args, message) in [
        (
            &["--backend=rust", "--trust-report=trust.json"][..],
            "--trust-report requires the JX backend",
        ),
        (
            &["--backend=llvm", "--trust-report=trust.json"],
            "--trust-report requires the JX backend",
        ),
        (&["--trust-report="], "--trust-report requires a file path"),
        (&["--trust-report"], "--trust-report requires a file path"),
        (
            &["--trust-report=trust.json", "--trust-report=other.json"],
            "duplicate --trust-report",
        ),
    ] {
        let mut all = vec!["build", "main.jx", "-o", "app"];
        all.extend_from_slice(args);
        failure(p.jx(&all), message);
        assert!(none(&p) && !p.0.join("other.json").exists());
    }
    // An existing report is kept and the program is not published.
    p.write("trust.json", "keep");
    failure(
        p.jx(&["build", "main.jx", "-o", "app", "--trust-report=trust.json"]),
        "trust.json: ",
    );
    assert!(!p.0.join("app").exists());
    assert_eq!(
        std::fs::read_to_string(p.0.join("trust.json")).unwrap(),
        "keep"
    );
    // An existing program is kept and the new report is removed again.
    std::fs::remove_file(p.0.join("trust.json")).unwrap();
    p.write("app", "old");
    failure(
        p.jx(&["build", "main.jx", "-o", "app", "--trust-report=trust.json"]),
        "app: ",
    );
    assert_eq!(std::fs::read_to_string(p.0.join("app")).unwrap(), "old");
    assert!(!p.0.join("trust.json").exists());
}
