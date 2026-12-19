//! Only local register fixtures and in-memory snapshots. No hardware or network.
use super::*;

const MODULES: &str = r#"import {registerBank, bankInfo, readRegisters, exchange} from "std.device"
import {readHoldingRequest as request, decodeHoldingResponse as decode} from "std.modbus"
import {logLine} from "std.log"
import {sha256} from "std.crypto"
import {gzip,gunzip} from "std.compress"
import {sqliteSnapshot,openSnapshot} from "std.db"
"#;

#[test]
fn acquisition_examples_keep_host_services_optional_and_vm_only() {
    let p = Project::new("industrial-examples");
    for (source, event) in [
        (
            include_str!("../../examples/registers.jx"),
            "registers.read",
        ),
        (
            include_str!("../../examples/industrial.jx"),
            "snapshot.checked",
        ),
    ] {
        p.write("main.jx", source);
        success(p.jx(&["check", "main.jx"]));
        success(p.jx(&["fmt", "main.jx", "--write"]));
        let expected = format!(
            "[555, 0, 100]\n{{\"level\":\"info\",\"event\":\"{event}\",\"unit\":17,\"count\":3}}\n"
        );
        assert_eq!(success(p.jx(&["run", "main.jx"])), expected);
        assert_eq!(success(p.jx(&["run", "main.jx", "--jit-hot=2"])), expected);
    }
    for (name, entry) in [
        ("device", "registerBank"),
        ("modbus", "readHoldingRequest"),
        ("log", "logLine"),
        ("crypto", "sha256"),
        ("compress", "gzip"),
        ("db", "sqliteSnapshot"),
    ] {
        p.write("main.jx", &format!("import {{{entry}}} from 'std.{name}'"));
        for backend in ["--backend=jx", "--backend=rust"] {
            failure(
                p.jx(&["build", "main.jx", backend, "-o", "app"]),
                &format!("std.{name} requires the VM"),
            );
            assert!(!p.0.join("app").exists());
        }
    }
}

#[test]
fn holding_registers_use_network_order_and_isolated_snapshots() {
    let p = Project::new("industrial-wire");
    let source = r#"
const raw = [555,0,100]
const device = registerBank(17,107,raw)
const alias = device
raw[0] = 0
const r = request(4660,17,107,3)
const reply = exchange(alias,r)
const data = decode(r, reply)
print(r)
print(reply)
print(data, alias==device, device)
data[0] = 22
print(readRegisters(device,107,1), JSON.stringify(bankInfo(device)))
const last = registerBank(255,65535,[65535])
const req = request(65535,255,65535,1)
print(decode(req,exchange(last,req)))
const words:i32[]=[]
for i in 0..125 {words.push(i)}
const first = request(0,0,0,125)
const full = exchange(registerBank(0,0,words),first)
print(full.length,full[8],decode(first,full)[124])
"#;
    assert_eq!(
        success(p.run(&format!("{MODULES}{source}"))),
        concat!(
            "[18, 52, 0, 0, 0, 6, 17, 3, 0, 107, 0, 3]\n",
            "[18, 52, 0, 0, 0, 9, 17, 3, 6, 2, 43, 0, 0, 0, 100]\n",
            "[555, 0, 100] true <register bank>\n",
            "[555] {\"unit\":17,\"first\":107,\"count\":3}\n",
            "[65535]\n259 250 124\n"
        )
    );
}

#[test]
fn rejects_inconsistent_frames_and_distinguishes_device_exceptions() {
    let p = Project::new("industrial-invalid");
    let setup = "const dev=registerBank(17,107,[555,0,100])\nconst r=request(42,17,107,3)\nconst reply=exchange(dev,r)\n";
    for (expr, reason) in [
        ("request(1,17,0,0)", "1..125"),
        ("request(1,17,0,126)", "1..125"),
        ("request(1,17,65535,2)", "address space"),
        ("request(1,256,0,1)", "unit must"),
        ("registerBank(1,0,[])", "1..4096"),
        ("registerBank(1,65535,[0,1])", "address space"),
        ("registerBank(1,0,[65536])", "0..65535"),
        ("readRegisters(dev,107,0)", "outside device"),
        ("readRegisters(dev,106,1)", "outside device"),
        ("exchange(dev,request(1,18,107,1))", "unit does not match"),
        ("exchange(dev,[0])", "header or length"),
        ("decode(r,[256])", "i32 bytes"),
        ("reply[0]=1;decode(r,reply)", "transaction or unit mismatch"),
        (
            "reply[6]=18;decode(r,reply)",
            "transaction or unit mismatch",
        ),
        ("reply[3]=1;decode(r,reply)", "header or length"),
        ("reply[5]=8;decode(r,reply)", "header or length"),
        ("reply[7]=4;decode(r,reply)", "function or byte count"),
        ("reply[8]=4;decode(r,reply)", "function or byte count"),
        ("r[7]=6;exchange(dev,r)", "holding registers request"),
        ("r[11]=4;decode(r,exchange(dev,r))", "exception 02"),
        ("decode(r,[0,42,0,0,0,3,17,131,4])", "exception 04"),
        ("bankInfo([1])", "expected a register bank"),
        ("readRegisters(dev,0)", "expects three arguments"),
    ] {
        let out = p.run(&format!("{MODULES}{setup}defer print(7)\n{expr}"));
        assert_eq!(out.stdout, b"7\n", "{expr}: {out:?}");
        failure(out, reason);
    }
}

#[test]
fn log_labels_reject_injection_and_omit_payloads() {
    let p = Project::new("industrial-log");
    assert_eq!(
        success(p.run(&format!(
            "{MODULES}print(logLine('warn','采样.超限',2,4096))"
        ))),
        "{\"level\":\"warn\",\"event\":\"采样.超限\",\"unit\":2,\"count\":4096}\n"
    );
    for expr in [
        "logLine('warn','raw\\nDONT_ECHO',2,1)",
        "logLine('info','\"DONT_ECHO',2,1)",
        "logLine('debug','DONT_ECHO',2,1)",
        "logLine('error','DONT_ECHO',2,4097)",
    ] {
        let out = p.run(&format!("{MODULES}print({expr})"));
        assert!(out.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&out.stderr).contains("DONT_ECHO"));
        failure(out, "logLine:");
    }
    failure(
        p.run(&format!(
            "{MODULES}logLine('info','{}',0,0)",
            "甲".repeat(22)
        )),
        "64 byte",
    );
}

#[test]
fn sha256_uses_standard_vectors_and_utf8_octets() {
    let p = Project::new("industrial-digest");
    let source = r#"
print(sha256(""))
print(sha256([97,98,99]))
print(sha256("中😀")==sha256([228,184,173,240,159,152,128]))
"#;
    assert_eq!(
        success(p.run(&format!("{MODULES}{source}"))),
        concat!(
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\ntrue\n"
        )
    );
    failure(p.run(&format!("{MODULES}sha256([1,-1])")), "i32 bytes");
    failure(
        p.run(&format!(
            "{MODULES}let s='x'\nfor i in 0..20 {{s+=s}}\nsha256(s+'x')"
        )),
        "input limit",
    );
}

#[test]
fn gzip_checks_member_integrity_trailing_data_and_expansion_budget() {
    let p = Project::new("industrial-gzip");
    assert_eq!(
        success(p.run(&format!(
            "{MODULES}print(gunzip(gzip([]),0),gunzip(gzip([255,0,1]),3))"
        ))),
        "[] [255, 0, 1]\n"
    );
    for (body, reason) in [
        ("gunzip(z,2)", "output limit"),
        ("gunzip(z,-1)", "in 0..262144"),
        ("gunzip(z,262145)", "in 0..262144"),
        (
            "z[z.length-8]=z[z.length-8]^1;gunzip(z,10)",
            "complete gzip member",
        ),
        ("z.pop();gunzip(z,10)", "complete gzip member"),
        ("z.push(0);gunzip(z,10)", "complete gzip member"),
        (
            "const other=gzip([]);for b in other {z.push(b)};gunzip(z,10)",
            "complete gzip member",
        ),
        ("gunzip([1,2,3],10)", "complete gzip member"),
        ("gzip([1.0])", "i32 bytes"),
    ] {
        let out = p.run(&format!("{MODULES}const z:i32[]=gzip([1,2,3])\n{body}"));
        assert!(out.stdout.is_empty(), "{body}");
        failure(out, reason);
    }
}

#[test]
fn sqlite_snapshot_preserves_maximum_bank_and_rejects_bad_images() {
    let p = Project::new("industrial-sqlite");
    let src = r#"
const words:i32[]=[]
for i in 0..4096 {words.push(i)}
const data=sqliteSnapshot(registerBank(7,61440,words))
const b=openSnapshot(data)
print(data[0],data[1],data[2],data[3],bankInfo(b).count,readRegisters(b,65534,2))
data[0]=0
print(readRegisters(b,61440,1))
openSnapshot(data)
"#;
    let out = p.run(&format!("{MODULES}{src}"));
    assert_eq!(
        out.stdout, b"83 81 76 105 4096 [4094, 4095]\n[0]\n",
        "{out:?}"
    );
    failure(out, "invalid SQLite register snapshot");
    failure(
        p.run(&format!(
            "{MODULES}const a:i32[]=[]\nfor i in 0..4097 {{a.push(0)}}\nregisterBank(1,0,a)"
        )),
        "count exceeds",
    );
}
