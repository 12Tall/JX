use super::*;

fn compare(case: &str, schemas: &[(&str, &str)], source: &str, expected: &str) {
    let p = Project::new(case);
    for &(path, text) in schemas {
        p.write(path, text);
    }
    p.write("main.jx", source);
    success(p.jx(&["check", "main.jx"]));
    assert_eq!(
        success(p.jx(&["run", "main.jx", "--check-safety"])),
        expected
    );
    for (name, flag) in [("elf", "--backend=jx"), ("reference", "--backend=rust")] {
        success(p.jx(&["build", "main.jx", flag, "--check-safety", "-o", name]));
    }
    for &(path, _) in schemas {
        fs::remove_file(p.0.join(path)).unwrap();
    }
    fs::remove_file(p.0.join("main.jx")).unwrap();
    for name in ["elf", "reference"] {
        let out = Command::new(p.0.join(name))
            .current_dir(&p.0)
            .env_clear()
            .output()
            .unwrap();
        assert_eq!(success(out), expected);
    }
}

#[test]
fn protoc_vectors_preserve_unicode_binary_and_integer_precision() {
    // protoc 3.21.12 --encode=demo.Event
    let wire = [
        8, 150, 1, 18, 7, 231, 148, 178, 240, 159, 153, 130, 26, 3, 1, 0, 18, 32, 1, 42, 2, 0, 255,
        48, 129, 128, 128, 128, 128, 128, 128, 16,
    ];
    let schema = r#"syntax="proto3"; package demo;
        message Event {
            int32 id=1; string name=2; repeated sint32 values=3;
            bool done=4; bytes payload=5; int64 time=6;
        }"#;
    let source = format!(
        r#"
import {{Event as Entry, encodeEvent, decodeEvent}} from './model.proto'
const msg = Entry(150, "甲🙂", [-1, 0, 9], true, [0,255], 9007199254740993)
const enc = encodeEvent(msg)
print(enc.ok, enc.bytes)
const dec = decodeEvent({wire:?})
const v = dec.value
print(dec.ok, dec.offset, v.id, v.name, v.values, v.done, v.payload, v.time)
print(encodeEvent(Entry()).bytes)
print(decodeEvent([18, 4, 0, 195, 169, 0]).value.name)
"#
    );
    compare(
        "pb-event",
        &[("model.proto", schema)],
        &source,
        &format!(
            "true {wire:?}\ntrue 32 150 甲🙂 [-1, 0, 9] true [0, 255] 9007199254740993\n[]\n\0é\0\n"
        ),
    );
}

#[test]
fn signed_extremes_fixed_width_and_max_field_number() {
    let schema = r#"syntax="proto3";
    message N {
        int32 a=1; sint32 b=2; uint32 c=3; int64 d=4; sint64 e=5;
        fixed32 f=6; sfixed32 g=7; sfixed64 h=8; repeated bool flags=9;
        repeated string notes=10; repeated fixed32 values=11; int32 last=536870911;
    }"#;
    // Reference bytes generated independently with protoc --encode=N.
    let wire = [
        8, 128, 128, 128, 128, 248, 255, 255, 255, 255, 1, 16, 255, 255, 255, 255, 15, 24, 255,
        255, 255, 255, 15, 32, 128, 128, 128, 128, 128, 128, 128, 128, 128, 1, 40, 255, 255, 255,
        255, 255, 255, 255, 255, 255, 1, 53, 255, 255, 255, 255, 61, 255, 255, 255, 255, 65, 1,
        224, 255, 255, 255, 255, 255, 255, 74, 2, 1, 0, 82, 2, 104, 105, 82, 3, 228, 184, 173, 90,
        8, 0, 0, 0, 0, 255, 255, 255, 255, 248, 255, 255, 255, 15, 1,
    ];
    let source = format!(
        r#"
import {{N, encodeN, decodeN}} from './numbers.proto'
const d = decodeN({wire:?})
const v = d.value
print(d.ok, v.a, v.b, v.c, v.d, v.e, v.f, v.g, v.h, v.flags, v.notes, v.values, v.last)
print(encodeN(v).bytes)
print(encodeN(N(c: -1)).ok, encodeN(N(f: 4294967296)).ok)
"#
    );
    compare(
        "pb-numbers",
        &[("numbers.proto", schema)],
        &source,
        &format!(
            "true -2147483648 -2147483648 4294967295 -9223372036854775808 -9223372036854775808 4294967295 -1 -8191 [true, false] [hi, 中] [0, 4294967295] 1\n{wire:?}\nfalse false\n"
        ),
    );
}

#[test]
fn older_reader_retains_unknown_fields_and_accepts_packed_and_unpacked() {
    let old = r#"syntax = "proto3"; message Row { int32 id=1; repeated int32 nums=2; }"#;
    let new =
        r#"syntax = "proto3"; message Row { int32 id=1; repeated int32 nums=2; string note=3; }"#;
    let source = r#"
import {decodeRow as older, encodeRow as send} from './old.proto'
import {decodeRow as newer} from './new.proto'
const d = older([8,1,26,2,104,105,16,7,18,2,8,9,8,2,16,10,32,129,0,45,1,2,3,4,49,0,1,2,3,4,5,6,7,10,1,3])
print(d.ok, d.value.id, d.value.nums, d.value.unknownFields)
d.value.id = 5
const round = newer(send(d.value).bytes)
print(round.ok, round.value.id, round.value.note, round.value.nums)
const groups = older([59,67,8,9,68,60])
print(groups.ok, send(groups.value).bytes, older([59,68]).ok)
"#;
    compare(
        "pb-unknown",
        &[("old.proto", old), ("new.proto", new)],
        source,
        "true 2 [7, 8, 9, 10] [26, 2, 104, 105, 32, 129, 0, 45, 1, 2, 3, 4, 49, 0, 1, 2, 3, 4, 5, 6, 7, 10, 1, 3]\ntrue 5 hi [7, 8, 9, 10]\ntrue [59, 67, 8, 9, 68, 60] false\n",
    );
}

#[test]
fn malformed_input_fails_at_field_start_without_partial_values() {
    let schema = r#"syntax = "proto3";
    message Record { int32 id=1; string text=2; repeated int32 list=3; bytes blob=4; }
    message Other { repeated fixed32 codes=1; }"#;
    let source = r#"
import {Record, decodeRecord as read, encodeRecord, decodeOther} from './data.proto'
fn bad(data:i32[]):bool {
    const result = read(data)
    if result.ok { return false }
    return result.value.id == 0
}
print(bad([0]),bad([7]),bad([11]),bad([12]),bad([14]),bad([15]),bad([128]))
print(bad([8,128]),bad([8,128,128,128,128,128,128,128,128,128,2]),bad([128,128,128,128,16]))
print(bad([18,2,65]),bad([18,2,192,128]),bad([8,9,18,1,255]),bad([8,-1]),bad([256]))
print(bad([26,1,128,8,1]),bad([33,0]),bad([45,0]),bad([50,255,255,255,255,15]))
print(decodeOther([10,3,1,2,3,8,0]).ok,read([8,7,18,2,65]).offset)
print(encodeRecord(Record(blob:[-1])).ok,encodeRecord(Record(unknownFields:[8])).ok)
"#;
    compare(
        "pb-invalid",
        &[("data.proto", schema)],
        source,
        "true true true true true true true\ntrue true true\ntrue true true true true\ntrue true true true\nfalse 2\nfalse false\n",
    );
}

#[test]
fn invalid_schemas_are_positioned_and_cannot_publish_artifacts() {
    let p = Project::new("pb-schema");
    p.write("main.jx", "import {M} from './schema.proto'\nprint(1)");
    for (body, reason) in [
        ("int32 a=0;", "field number"),
        ("int32 a=536870912;", "field number"),
        ("int32 a=19000;", "are reserved"),
        ("int32 a=1; bytes b=1;", "duplicate protobuf field"),
        ("int32 a=2; reserved 1 to 4;", "reserved name or number"),
        ("reserved \"x\"; bool x=1;", "reserved name or number"),
        ("double x=1;", "unsupported protobuf field type"),
        ("int32 x=1", "expected ';'"),
        ("string unknownFields=1;", "conflicts with JX"),
    ] {
        p.write(
            "schema.proto",
            &format!("syntax='proto3';\nmessage M {{ {body} }}"),
        );
        let out = p.jx(&["check", "main.jx"]);
        assert!(String::from_utf8_lossy(&out.stderr).contains("schema.proto:2:"));
        failure(out, reason);
        failure(p.jx(&["build", "main.jx", "-o", "app"]), reason);
        assert!(!p.0.join("app").exists());
    }
    p.write("schema.proto", "syntax='proto3'; message M {string s=1;}");
    failure(
        p.run("import {$utf8Char} from './schema.proto'"),
        "does not export",
    );
    symlink("main.jx", p.0.join("wrong.proto")).unwrap();
    failure(
        p.run("import {} from './wrong.proto'"),
        "expected a .proto file",
    );
}

#[test]
fn schema_evolution_checks_numbers_types_cardinality_and_reservations() {
    let p = Project::new("pb-compat");
    p.write("old.proto","syntax='proto3'; package demo; message M { int32 id=1; string text=2; reserved 10 to max; }");
    let args = ["check", "new.proto", "--against", "old.proto"];
    for body in [
        "int32 id=1; string text=2; bool ok=3;",
        "reserved 2; int32 id=1;",
    ] {
        p.write("new.proto",&format!("syntax='proto3'; package demo; message M {{ {body} reserved 10 to 20, 21 to max; }}"));
        success(p.jx(&args));
    }
    for (body, error) in [
        ("int32 id=1;", "must reserve number 2"),
        ("repeated int32 id=1;", "incompatible protobuf field"),
        ("sint32 id=1;", "incompatible protobuf field"),
        ("int32 key=1;", "incompatible protobuf field"),
        ("int32 id=3;", "renumbered"),
        ("int32 id=1; string text=2;", "keep number 10 reserved"),
    ] {
        p.write(
            "new.proto",
            &format!("syntax='proto3'; package demo; message M {{ {body} }}"),
        );
        failure(p.jx(&args), error);
    }
}

#[test]
fn exact_message_limit_and_schema_names_do_not_shadow_locals() {
    let schema = "syntax='proto3'; message input { bytes data=1; }";
    let source = r#"
import {input as Packet,encodeinput as encode,decodeinput as decode} from './limits.proto'
const m = Packet()
for i in 0..65532 { m.data.push(0) }
const out = encode(m)
print(out.ok, out.bytes.length)
const back = decode(out.bytes)
print(back.ok, back.value.data.length)
m.data.push(0)
out.bytes.push(0)
print(encode(m).ok, decode(out.bytes).ok)
const groups: i32[] = []
for i in 0..32 { groups.push(11) }
for i in 0..32 { groups.push(12) }
print(decode(groups).ok)
groups[32] = 11
groups.push(12)
groups.push(12)
print(decode(groups).ok)
"#;
    compare(
        "pb-limits",
        &[("limits.proto", schema)],
        source,
        "true 65536\ntrue 65532\nfalse false\ntrue\nfalse\n",
    );
}
