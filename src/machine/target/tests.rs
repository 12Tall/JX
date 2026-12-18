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
    target.runtime.decimal = None;
    target.runtime.compare = None;
    target.runtime.workers = None;
    assert_eq!(image(&target, &graph), baseline);
    let path = dir.0.join("scalar");
    crate::machine::host::publish(&path, &baseline).unwrap();
    let result = std::process::Command::new(path).output().unwrap();
    assert!(result.status.success());
    assert_eq!(result.stdout, b"42\n");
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
    let result = std::process::Command::new(path)
        .current_dir(&dir.0)
        .output()
        .unwrap();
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
