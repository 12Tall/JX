//! Check runtime-only platform services on isolated VM, JX and Rust runs.
use super::{
    file_tools::{compare, expect},
    *,
};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

#[test]
fn directory_edits_are_exclusive_and_never_recursive() {
    let source = r#"
import {makeDir as create, removeDir, readDir} from "std.fs"
import {currentDir} from "std.os"
const here, ce = currentDir()
if ce == null { print(here) }
const path, e = create("新")
if e == null { print(path) }
const _, duplicate = create("新")
const _, missing = create("none/sub")
const _, empty = create("")
print(duplicate, missing, empty)
const list, le = readDir("新", 0)
if le == null { print(list.length) }
const old, removed = removeDir("新")
if removed == null { print(old) }
const _, gone = removeDir("新")
const _, kept = removeDir("full")
const _, link = removeDir("alias")
print(gone, kept, link)
"#;
    compare("platform-edits", source, false, |cwd, mut cmd| {
        fs::create_dir(cwd.join("full")).unwrap();
        fs::write(cwd.join("full/item"), "original").unwrap();
        symlink("full", cwd.join("alias")).unwrap();
        expect(
            cmd.output().unwrap(),
            0,
            &format!(
                "{}\n新\nAlreadyExists NotFound InvalidPath\n0\n新\nNotFound NotEmpty NotFound\n",
                cwd.canonicalize().unwrap().display()
            ),
            "",
        );
        assert!(!cwd.join("新").exists());
        assert!(cwd.join("alias").is_symlink());
        assert_eq!(fs::read(cwd.join("full/item")).unwrap(), b"original");
    });
}

#[test]
fn directory_listing_preserves_names_across_batches_and_checks_bytes() {
    let source = r#"
import {readDir} from "std.fs"
import {split} from "std.string"
import {fromCode} from "std.ascii"
fn show(path:string,n:i32):i32 {
    const names, e = readDir(path,n)
    if e == null {
        if path == "many" { print(split(names,fromCode(0)).length) }
        else { print(names) }
    } else { print(e) }
    return 0
}
show("many",65536)
show("small",5)
show("small",4)
show("bad",1)
show("bad",0)
show("",-1)
show("",1)
show("absent",5)
show("small",16777217)
"#;
    compare("platform-list", source, false, |cwd, mut cmd| {
        for dir in ["small", "bad", "many"] {
            fs::create_dir(cwd.join(dir)).unwrap();
        }
        fs::write(cwd.join("small/.甲\n"), []).unwrap();
        fs::write(cwd.join("bad").join(OsStr::from_bytes(b"\xff")), []).unwrap();
        for i in 0..300 {
            fs::write(cwd.join(format!("many/name{i}")), []).unwrap();
        }
        expect(
            cmd.output().unwrap(),
            0,
            "300\n.甲\n\nTooLarge\nInvalidUtf8\nTooLarge\nInvalidLimit\nInvalidPath\nNotFound\nInvalidLimit\n",
            "",
        );
    });
}

#[test]
fn environment_is_exact_runtime_only_and_validates_requested_value() {
    let source = r#"
import {getEnv as lookup, processId} from "std.os"
import {fromCode} from "std.ascii"
fn show(name:string):i32 {
    const value, e = lookup(name)
    if e == null { print(value.length,value) } else { print(e) }
    return 0
}
print(processId()>0,processId()==processId())
show("JX_TEST")
show("JX_TEST_")
show("JX_EMPTY")
show("JX_BAD")
show("")
show("a=b")
show("bad"+fromCode(0))
"#;
    compare("platform-env", source, false, |_, mut cmd| {
        cmd.env("JX_TEST_LONG", "other")
            .env("JX_TEST", "甲=🙂")
            .env("JX_EMPTY", "")
            .env("JX_BAD", OsStr::from_bytes(b"\xff"));
        expect(
            cmd.output().unwrap(),
            0,
            "true true\n3 甲=🙂\nNotFound\n0 \nInvalidUtf8\nInvalidName\nInvalidName\nInvalidName\n",
            "",
        );
    });
}

#[test]
fn child_arguments_are_literal_and_exit_is_distinct_from_launch_failure() {
    let source = r#"
import {runProcess} from "std.os"
import {fromCode} from "std.ascii"
fn run(path:string,args:string[]):i32 {
    const code, e = runProcess(path,args)
    if e == null { return code + 1 }
    print(e)
    return -1
}
const args:string[] = ["","a b","*","$(ignored)"]
args.push("甲"+fromCode(33))
print("start")
print(run("./child",args))
print(run("./exit",[]))
run("./missing",[])
run("./noexec",[])
run("child",[])
run("./child",["x"+fromCode(0)])
run("./signal",[])
print(args.length)
"#;
    compare("platform-child", source, false, |cwd, mut cmd| {
        for (name, body) in [
            (
                "child",
                "test -z \"$JX_TEST\" || exit 2\nprintf '<%s>\\n' \"$@\"\nexit 127",
            ),
            ("exit", "exit 255"),
            ("signal", "kill -TERM $$"),
        ] {
            let path = cwd.join(name);
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::write(cwd.join("noexec"), "file").unwrap();
        expect(
            cmd.env("JX_TEST", "parent").output().unwrap(),
            0,
            concat!(
                "start\n<>\n<a b>\n<*>\n<$(ignored)>\n<甲!>\n128\n256\n",
                "NotFound\nPermissionDenied\nInvalidPath\nInvalidArgument\nSignaled\n5\n"
            ),
            "",
        );
    });
}

#[test]
fn child_argument_limits_and_repeated_waits() {
    let source = r#"
import {runProcess} from "std.os"
fn test(args:string[]):i32 {
    const code, e = runProcess("/bin/true",args)
    if e == null { return code }
    print(e)
    return -1
}
const args:string[]=[]
for i in 0..128 { args.push("") }
print(test(args))
args.push("")
print(test(args))
let text="a"
for i in 0..16 { text+=text }
print(test([text.slice(1,65536)]))
print(test([text]))
let sum=0
for i in 0..12 { sum+=test([]) }
print(sum)
"#;
    compare("platform-args", source, false, |_, mut cmd| {
        expect(
            cmd.output().unwrap(),
            0,
            "0\nTooLarge\n-1\n0\nTooLarge\n-1\n0\n",
            "",
        );
    });
}

#[test]
fn unsupported_targets_reject_linked_calls_before_publication() {
    let p = Project::new("platform-targets");
    for (module, op, args, service) in [
        ("fs", "makeDir", "'unused'", "directory"),
        ("os", "getEnv", "'JX_TEST'", "environment"),
        ("os", "runProcess", "'./child',[]", "child process"),
        ("os", "processId", "", "process"),
        ("time", "unixMillis", "", "wall clock"),
        ("time", "monotonicNanos", "", "monotonic clock"),
        ("random", "secureI32", "", "system random"),
    ] {
        let binding = if args.is_empty() { "" } else { "const _, e =" };
        p.write(
            "main.jx",
            &format!(
                "import {{{op} as call}} from 'std.{module}'\nif false {{ {binding}call({args}) }}"
            ),
        );
        success(p.jx(&["check", "main.jx"]));
        for target in ["x86_64-windows", "aarch64-linux", "aarch64-none-virt"] {
            if op == "processId" && target != "aarch64-none-virt" {
                continue;
            }
            failure(
                p.jx(&[
                    "build",
                    "main.jx",
                    "--backend=jx",
                    &format!("--target={target}"),
                    "-o",
                    "app",
                ]),
                &format!("{target}: runtime service unavailable: {service}"),
            );
            assert!(!p.0.join("app").exists());
        }
        assert!(!p.0.join("unused").exists());
    }
}

#[test]
fn child_status_requires_its_own_guard() {
    let p = Project::new("platform-guard");
    p.write("main.jx", "import {runProcess,getEnv} from 'std.os'\nconst code, e=runProcess('./child',[])\nconst _, other=getEnv('JX_TEST')\nif other==null {print(code)}");
    for command in [
        vec!["check", "main.jx"],
        vec!["build", "main.jx", "-o", "app"],
    ] {
        failure(p.jx(&command), "unchecked result 'code'");
    }
    assert!(!p.0.join("app").exists());
}
