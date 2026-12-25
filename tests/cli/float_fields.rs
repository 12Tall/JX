//! Class and struct fields of type f64. The standalone x86-64 Linux program
//! must match the VM in output, exit status, error message and position.
use super::*;

const VALUES: &str = r#"
class P(x: f64, y: f64 = 2.5) {
    norm(): f64 => this.x * this.x + this.y * this.y
    move(d: f64) { this.x += d }
}
const p = P(1.5, 2)
print(p, p.x + p.y, p.norm(), P(3), P(y: 1, x: 2))
p.x = 3
p.y -= 0.25
p.y *= 2
p.y /= 4
p.y %= 0.5
p.move(1)
p.x++
p.x ??= 9
print(p.x, p.y, `${p}`, JSON.stringify(p))
p.x = -0.0
print(p, JSON.stringify(p))
p.x = 1e308
p.x *= 10
print(p.x)
p.x -= p.x
print(p.x == p.x, p)
fn rhs(q: P): f64 { q.x = 100; return 1 }
p.x = 2
p.x += rhs(p)
print(p.x)
struct S { v: f64, n: i32 }
const s = S { v: 1, n: 2 }
s.v += 0.5
print(s)
"#;
const VALUES_OUTPUT: &str = "\
P {x: 1.5, y: 2} 3.5 6.25 P {x: 3, y: 2.5} P {x: 2, y: 1}
5 0.375 P {x: 5, y: 0.375} {\"x\":5.0,\"y\":0.375}
P {x: 0, y: 0.375} {\"x\":-0.0,\"y\":0.375}
Infinity
false P {x: NaN, y: 0.375}
3
S {v: 1.5, n: 2}
";

// Fields of both widths share an object, so a wrong offset or a managed
// field at a misread offset shows up here.
const SHAPES: &str = r#"
class M(a: i32, b: f64, c: string, d: i64, e: f64, f: bool, g: f64[]) {}
const m = M(1, 2.5, "s", 3, 4.5, true, [0.5])
m.c = "t" + String(m.b)
m.e = m.b * 2
m.b = m.a
m.g.push(m.e)
print(m, JSON.stringify(m))
interface Shape { area(): f64 }
class Circle(r: f64): Shape { area(): f64 => this.r * this.r * 3.0 }
class Rect(w: f64, h: f64): Shape { area(): f64 => this.w * this.h }
const shapes: Shape[] = [Circle(1.5), Rect(2, 3.5)]
let total = 0.0
for s in shapes { total += s.area() }
print(total)
class Base(x: f64) { get(): f64 => this.x }
class Derived(y: f64, n: i32): Base(y) { get(): f64 => this.x + this.y }
fn show(b: Base): f64 => b.get()
const d = Derived(2.5, 3)
d.x = 9
print(show(d), show(Base(1.25)), d)
class V(x: f64, y: f64) {
    operator +(o: V): V => V(this.x + o.x, this.y + o.y)
    operator *(k: f64): V => V(this.x * k, this.y * k)
}
print((V(1.5, 2) + V(1, 1)) * 2)
class Box<T>(value: T) { get(): T => this.value }
const box = Box<f64>(2.5)
box.value += 1
print(box.get(), box)
const ps: V[] = []
for i in 0..4 { ps.push(V(f64(i) / 2.0, i)) }
ps[2].x += 10.5
print(ps, ps[1] == ps[1], ps[1] == V(0.5, 1))
const o = {v: ps[3], n: 2}
o.v.x *= o.n
print(o)
"#;
const SHAPES_OUTPUT: &str = "\
M {a: 1, b: 1, c: t2.5, d: 3, e: 5, f: true, g: [0.5, 5]} {\"a\":1,\"b\":1.0,\"c\":\"t2.5\",\"d\":3,\"e\":5.0,\"f\":true,\"g\":[0.5,5.0]}
13.75
11.5 1.25 Derived {x: 9, y: 2.5, n: 3}
V {x: 5, y: 6}
3.5 Box<f64> {value: 3.5}
[V {x: 0, y: 0}, V {x: 0.5, y: 1}, V {x: 11.5, y: 2}, V {x: 1.5, y: 3}] true false
{v: V {x: 3, y: 3}, n: 2}
";

const ERRORS: [(&str, &str); 5] = [
    (
        "class P(x: f64) {}\nconst n: i64 = 5\nconst p = P(1)\np.x += n\n",
        "main.jx:4:5: i64 and f64 require an explicit conversion",
    ),
    (
        "class P(x: f64) {}\nconst n: i64 = 5\nconst p = P(1)\np.x = n\n",
        "main.jx:4:3: i64 and f64 require an explicit conversion",
    ),
    (
        "class P(x: f64) {}\nconst p = P(1)\np.x += u64(4)\n",
        "main.jx:3:5: u64 and f64 require an explicit conversion",
    ),
    (
        "class P(x: f64) {}\nconst o = {v: 2, w: \"a\"}\nconst p = P(o.v)\np.x += o.v\nprint(p)\np.x = o.w\n",
        "main.jx:6:3: expected a number",
    ),
    (
        "class P(x: f64) {}\nconst o = {w: \"a\"}\nconst p = P(1)\nprint(p)\np.x += o.w\n",
        "main.jx:5:5: string concatenation requires two strings; use String(value)",
    ),
];

#[test]
fn float_fields_match_the_vm_in_standalone_programs() {
    let p = Project::new("float-fields");
    for (source, expected) in [(VALUES, VALUES_OUTPUT), (SHAPES, SHAPES_OUTPUT)] {
        assert_eq!(success(p.run(source)), expected);
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            let _ = fs::remove_file(p.0.join("app"));
            success(machine::compile(&p));
            assert_eq!(success(p.app()), expected);
        }
    }
}

#[test]
fn float_field_errors_keep_the_vm_message_and_position() {
    let p = Project::new("float-field-errors");
    for (source, expected) in ERRORS {
        let vm = p.run(source);
        assert!(!vm.status.success(), "{source}");
        assert_eq!(String::from_utf8_lossy(&vm.stderr).trim_end(), expected);
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            let _ = fs::remove_file(p.0.join("app"));
            let built = machine::compile(&p);
            // Mixed static types already fail when building.
            let out = if built.status.success() {
                p.app()
            } else {
                built
            };
            assert_eq!(
                (out.status.code(), out.stdout, out.stderr),
                (vm.status.code(), vm.stdout, vm.stderr),
                "{source}"
            );
        }
    }
}

// Windows keeps both words of the field. AArch64 has no f64 and must not
// store half of one.
#[test]
fn cross_targets_store_whole_float_fields_or_reject_them() {
    let p = Project::new("float-field-targets");
    let build = |target: &str| {
        p.jx(&[
            "build",
            "main.jx",
            "--backend=jx",
            &format!("--target={target}"),
            "-o",
            "app",
        ])
    };
    for source in [
        "class P(x: f64) {}\nconst p = P(1.5)\np.x = 2.5\nprint(p.x)\n",
        "struct P { x: f64 }\nconst p = P { x: 1.5 }\np.x = 2.5\nprint(p.x)\n",
    ] {
        p.write("main.jx", source);
        failure(build("aarch64-linux"), "unsupported value type");
        assert!(!p.0.join("app").exists());
        success(build("x86_64-windows"));
        let image = fs::read(p.0.join("app")).unwrap();
        // stosq; mov rax,[rdi+4]; mov [rdi+4],rax. tools/windows_probe.py
        // runs such programs.
        for code in [
            &[0x48, 0xab][..],
            &[0x48, 0x8b, 0x87, 4, 0, 0, 0],
            &[0x48, 0x89, 0x87, 4, 0, 0, 0],
        ] {
            assert!(image.windows(code.len()).any(|w| w == code), "{code:x?}");
        }
        fs::remove_file(p.0.join("app")).unwrap();
    }
}
