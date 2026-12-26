use super::*;
use crate::module::tests::Fixture;

fn load(dir: &Fixture, source: &str) -> ModuleGraph {
    let path = dir.write("main.jx", source);
    let mut graph = ModuleGraph::from_file(&path).unwrap();
    crate::inheritance::link_graph(&mut graph).unwrap();
    graph
}

fn image(target: &LinuxX64, graph: &ModuleGraph) -> Vec<u8> {
    target.image(graph, None).unwrap_or_else(|e| panic!("{e}"))
}

fn rejects(target: &LinuxX64, graph: &ModuleGraph, reason: &str) {
    let error = target.image(graph, None).unwrap_err().to_string();
    assert!(error.contains(reason), "{error}");
}

// Another test may fork while publish still holds the new image open. Its
// child keeps that writable descriptor until exec, so a launch can briefly
// see ETXTBSY. Only this shared test process has the race.
fn launch(command: &mut std::process::Command) -> std::process::Output {
    for _ in 0..200 {
        match command.output() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            result => return result.unwrap(),
        }
    }
    panic!("the image stayed busy for two seconds");
}

#[test]
fn changing_services_rechecks_the_same_graph_and_imported_initializer() {
    let dir = Fixture::new();
    dir.write("lib.jx", "export const label:string=String(20)");
    let graph = load(&dir, "import {label} from './lib.jx'; print(label)");
    let mut target = LinuxX64::new();
    let baseline = image(&target, &graph);
    target.runtime.heap = false;
    rejects(&target, &graph, "allocator");
    rejects(&target, &graph, "lib.jx");
    target.runtime.heap = true;
    assert_eq!(image(&target, &graph), baseline);
}

#[test]
fn scalar_image_ignores_unused_services_and_helpers() {
    let dir = Fixture::new();
    let graph = load(&dir, "print(42)");
    let mut target = LinuxX64::new();
    let baseline = image(&target, &graph);
    target.runtime.heap = false;
    target.runtime.clock = false;
    target.runtime.threads = false;
    target.runtime.synchronization = false;
    target.runtime.file_read = false;
    target.runtime.read_text = None;
    target.runtime.decimal = None;
    target.runtime.compare = None;
    target.runtime.workers = None;
    assert_eq!(image(&target, &graph), baseline);
    let path = dir.0.join("scalar");
    crate::machine::host::publish(&path, &baseline).unwrap();
    let result = launch(&mut std::process::Command::new(path));
    assert!(result.status.success());
    assert_eq!(result.stdout, b"42\n");

    let unused = load(
        &dir,
        "import {readText} from 'std.fs'\nimport {join} from 'std.task'\nprint(42)",
    );
    assert_eq!(image(&target, &unused), image(&LinuxX64::new(), &unused));
}

#[test]
fn straight_line_scalar_reassignments_do_not_require_a_heap() {
    let dir = Fixture::new();
    let graph = load(
        &dir,
        r#"let value=3
print(value)
value=true
print(value)
value=4294967296
print(value)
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
    let mut target = LinuxX64::new();
    target.runtime.heap = false;
    let binary = image(&target, &graph);
    assert_eq!(binary, image(&LinuxX64::new(), &graph));
    let path = dir.0.join("reassign");
    crate::machine::host::publish(&path, &binary).unwrap();
    let result = launch(&mut std::process::Command::new(path));
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        result.stdout,
        b"3\ntrue\n4294967296\n7 8\nfalse true\n4294967297 4294967298\n"
    );
    assert!(result.stderr.is_empty());
}

#[test]
fn file_service_and_helper_are_checked_separately_in_imported_initializers() {
    let dir = Fixture::new();
    dir.write(
        "lib.jx",
        "import {readText as load} from 'std.fs'\nconst _, e = load('missing',1)\nexport const ok = e == null",
    );
    let graph = load(&dir, "import {ok} from './lib.jx'\nprint(ok)");
    let mut target = LinuxX64::new();
    let baseline = image(&target, &graph);
    target.runtime.synchronization = false;
    target.runtime.file_read = false;
    rejects(
        &target,
        &graph,
        "lib.jx:2:14: JX backend: x86_64-linux requires file read",
    );
    target.runtime.file_read = true;
    let helper = target.runtime.read_text.take();
    rejects(&target, &graph, "readText runtime");
    target.runtime.read_text = helper;
    assert_eq!(image(&target, &graph), baseline);

    let error = Target::WindowsX86_64
        .image(&graph, None, false)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains(
            "lib.jx:2:14: JX backend: x86_64-windows: runtime service unavailable: file read"
        ),
        "{error}"
    );
}

#[test]
fn file_tools_check_only_the_services_their_calls_use() {
    let dir = Fixture::new();
    let mut target = LinuxX64::new();
    target.runtime.file_read = false;
    target.runtime.file_create = false;
    target.runtime.stdin = false;
    target.runtime.process = false;
    let join = load(
        &dir,
        "import {joinPath} from 'std.path'\nconst p, e = joinPath('a', 'b')",
    );
    image(&target, &join);
    let helper = target.runtime.read_text.take();
    rejects(&target, &join, "file tools runtime");
    target.runtime.read_text = helper;
    for (source, reason) in [
        (
            "import {argCount} from 'std.process'\nargCount()",
            "process",
        ),
        (
            "import {setExitCode} from 'std.process'\nsetExitCode(2)",
            "process",
        ),
        (
            "import {arg} from 'std.process'\nconst a, e = arg(0)",
            "process",
        ),
        (
            "import {writeTextNew} from 'std.fs'\nconst n, e = writeTextNew('x', '')",
            "file create",
        ),
        (
            "import {readStdin} from 'std.io'\nconst s, e = readStdin(10)",
            "standard input",
        ),
        (
            "import {writeStderr} from 'std.io'\nconst n, e = writeStderr('x')",
            "output",
        ),
        (
            "import {writeStdout} from 'std.io'\nconst n, e = writeStdout('x')",
            "output",
        ),
    ] {
        let graph = load(&dir, source);
        image(&LinuxX64::new(), &graph);
        target.runtime.write = reason != "output";
        rejects(&target, &graph, &format!("x86_64-linux requires {reason}"));
        assert!(Target::WindowsX86_64.image(&graph, None, false).is_err());
    }
}

#[test]
fn synchronization_is_required_even_in_an_untaken_error_cleanup() {
    let dir = Fixture::new();
    let graph = load(
        &dir,
        "import {cancelGroup} from 'std.task'\nfn run(x:i32):i32 {if x==0 {\nerrdefer cancelGroup()\n} return x}\nprint(run(1))",
    );
    let mut target = LinuxX64::new();
    let baseline = image(&target, &graph);
    target.runtime.file_read = false;
    target.runtime.synchronization = false;
    rejects(
        &target,
        &graph,
        "main.jx:3:10: JX backend: x86_64-linux requires synchronization",
    );
    target.runtime.synchronization = true;
    assert_eq!(image(&target, &graph), baseline);
}

#[test]
fn worker_services_and_entry_relocations_are_mandatory() {
    let dir = Fixture::new();
    let graph = load(
        &dir,
        "import {setDeadline} from 'std.task'; parallel all {setDeadline(500)}",
    );
    let mut target = LinuxX64::new();
    image(&target, &graph);
    target.runtime.clock = false;
    rejects(&target, &graph, "monotonic clock");
    target.runtime.clock = true;
    target.runtime.threads = false;
    rejects(&target, &graph, "threads");
    target.runtime.threads = true;
    target.runtime.synchronization = false;
    rejects(&target, &graph, "synchronization");
    target.runtime.synchronization = true;
    target.runtime.workers = None;
    rejects(&target, &graph, "worker runtime");
    target.runtime.workers = Some(&[64; 3]);
    rejects(&target, &graph, "truncated worker table");
    // A valid length field with entry offsets inside the table is not code.
    static BAD: [u8; 65] = {
        let mut bytes = [0; 65];
        bytes[0] = 65;
        bytes
    };
    target.runtime.workers = Some(&BAD);
    rejects(&target, &graph, "invalid worker relocation");
}

#[test]
fn deferred_and_implicit_calls_resolve_before_publication() {
    let dir = Fixture::new();
    let graph = load(&dir, "defer print(1.25)");
    let mut target = LinuxX64::new();
    image(&target, &graph);
    target.runtime.write = false;
    rejects(&target, &graph, "output");
    target.runtime.write = true;
    for bad in [None, Some(&[0u8; 4][..]), Some(&[8, 0, 0, 0, 1][..])] {
        target.runtime.decimal = bad;
        rejects(&target, &graph, "decimal helper");
    }
    // Even when this input skips the branch, its error cleanup is linked.
    let branch = load(
        &dir,
        "fn fail(x:i32):i32 {if (x==0) {errdefer print(1.25);return 1/x} return x}\nfail(1)",
    );
    image(&LinuxX64::new(), &branch);
    target.runtime.decimal = None;
    rejects(&target, &branch, "decimal helper");
    target.runtime.write = false;
    rejects(&target, &branch, "output");
    target.runtime.write = true;
    let graph = load(
        &dir,
        "import {deepEqual} from 'std.compare'; const a:i32[]=[1]; print(deepEqual(a,a))",
    );
    image(&target, &graph);
    target.runtime.compare = None;
    rejects(&target, &graph, "comparison helper");
}

#[test]
fn relocated_frames_and_cells_run_from_a_different_working_directory() {
    let dir = Fixture::new();
    let graph = load(
        &dir,
        "fn twice(x:i32):i32 {return x*2}\nfn run(x:i32):i32 {return twice(x)}\nconst a:i32[]=[run(21)];print(a[0])",
    );
    let mut target = LinuxX64::new();
    let baseline = image(&target, &graph);
    target.map.data += 0x10_0000;
    let moved = image(&target, &graph);
    assert_ne!(baseline, moved);
    let path = dir.0.join("moved");
    crate::machine::host::publish(&path, &moved).unwrap();
    let result = launch(std::process::Command::new(path).current_dir(&dir.0));
    assert!(result.status.success(), "{result:?}");
    assert_eq!(result.stdout, b"42\n");
    target.map.end = target.map.data + 4096;
    rejects(&target, &graph, "memory regions");
    target.map = MemoryMap::LINUX;
    assert_eq!(image(&target, &graph), baseline);
    target.map.data = 0xefff_f000;
    rejects(&target, &graph, "32-bit data");
    target.map.data = u64::MAX - 4095;
    rejects(&target, &graph, "size overflow");
}

#[test]
fn full_width_scratch_may_cross_the_tagged_address_limit() {
    let dir = Fixture::new();
    let graph = load(&dir, "const a:i32[]=[1];print(a==a)");
    let mut target = LinuxX64::new();
    target.map.data = 0xeff0_0000;
    let base = target.map.data;
    let image = image(&target, &graph);
    let data_header = 64 + 2 * 56;
    let memory_size = u64::from_le_bytes(
        image[data_header + 40..data_header + 48]
            .try_into()
            .unwrap(),
    );
    assert!(base + memory_size >= 0xf000_0000);
}

#[test]
fn elf_checks_alignment_overlap_and_exact_end_without_allocating_bss() {
    let mut map = MemoryMap::LINUX;
    map.end = map.data + 4096;
    assert!(map.image(&[0xc3], 4096).is_ok());
    assert!(map.image(&[0xc3], 4097).is_err());
    assert!(map.image(&[0xc3], usize::MAX).is_err());
    map.text += 1;
    assert!(map.image(&[0xc3], 0).is_err());
    map.text = map.data;
    assert!(map.image(&[0xc3], 1).is_err());
    map.text = u64::MAX - 4095;
    assert!(map.image(&[0; 4096], 0).is_err());
}

#[test]
fn directory_environment_and_child_capabilities_are_independent() {
    let dir = Fixture::new();
    let mut target = LinuxX64::new();
    let dirs = load(
        &dir,
        "import {readDir} from 'std.fs'\nconst _, e = readDir('.',32)",
    );
    let env = load(
        &dir,
        "import {getEnv} from 'std.os'\nconst _, e = getEnv('JX_TEST')",
    );
    let child = load(
        &dir,
        "import {runProcess} from 'std.os'\nconst _, e = runProcess('./child',[])",
    );
    let pid = load(&dir, "import {processId} from 'std.os'\nprint(processId())");
    target.runtime.directories = false;
    rejects(&target, &dirs, "requires directory");
    image(&target, &env);
    target.runtime.environment = false;
    rejects(&target, &env, "requires environment");
    image(&target, &child);
    target.runtime.child_process = false;
    rejects(&target, &child, "requires child process");
    image(&target, &pid);
    target.runtime.process = false;
    rejects(&target, &pid, "requires process");
    target.runtime.read_text = None;
    target.runtime.heap = false;
    let unused = load(
        &dir,
        "import {getEnv,runProcess} from 'std.os'\nimport {makeDir} from 'std.fs'\nprint(42)",
    );
    image(&target, &unused);
    target.runtime.heap = true;
    target.runtime.directories = true;
    rejects(&target, &dirs, "file tools runtime");
}

#[test]
fn time_and_entropy_services_are_independent() {
    let dir = Fixture::new();
    let wall = load(
        &dir,
        "import {unixMillis} from 'std.time'\nprint(unixMillis())",
    );
    let mono = load(
        &dir,
        "import {monotonicNanos} from 'std.time'\nprint(monotonicNanos())",
    );
    let entropy = load(&dir, "import {secureI32} from 'std.random'\nsecureI32()");
    let pure = load(
        &dir,
        "import {RandomV1} from 'std.random'\nimport {formatUtc} from 'std.time'\nprint(RandomV1(0).nextI32(), formatUtc(0))",
    );
    let mut target = LinuxX64::new();
    let baseline = image(&target, &pure);
    target.runtime.wall_clock = false;
    rejects(&target, &wall, "requires wall clock");
    image(&target, &mono);
    target.runtime.clock = false;
    rejects(&target, &mono, "requires monotonic clock");
    image(&target, &entropy);
    target.runtime.system_random = false;
    rejects(&target, &entropy, "requires system random");
    assert_eq!(image(&target, &pure), baseline);
}
