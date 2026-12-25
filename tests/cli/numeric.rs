//! Public numerical contracts on the VM and standalone Linux x86-64 backend.
use super::*;

const IMPORT: &str = "import {sum,dot,mean,variance,stddev,matmul,solve,fft,ifft,interpolate,trapezoid} from 'std.numeric'\n";

#[test]
fn example_solves_and_reconstructs_data() {
    let p = Project::new("numeric-example");
    p.write("main.jx", include_str!("../../examples/numeric.jx"));
    success(p.jx(&["check", "main.jx"]));
    success(p.jx(&["fmt", "main.jx", "--write"]));
    let expected = "2 1 20\n[1, 2] [2, 5]\n[8, 0, -4, 0] [0, 0, 0, 0]\n[1, 3, 1, 3]\n3 7\n";
    for flag in [None, Some("--jit"), Some("--jit-hot=2")] {
        let mut args = vec!["run", "main.jx"];
        args.extend(flag);
        assert_eq!(success(p.jx(&args)), expected);
    }
    failure(
        p.jx(&["build", "main.jx", "--backend=rust", "-o", "app"]),
        "std.numeric requires the VM",
    );
    assert!(!p.0.join("app").exists());
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        success(p.jx(&["build", "main.jx", "-o", "app"]));
        fs::remove_file(p.0.join("main.jx")).unwrap();
        assert_eq!(success(p.app()), expected);
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn standalone_numeric_results_preserve_aliases_and_survive_caught_errors() {
    let p = Project::new("numeric-standalone");
    let source = r#"import {sum as total, stddev, solve as linear, matmul, fft, ifft} from "std.numeric"
const a = [0, 1, 1, 2]
const rhs = [2, 5]
const x = linear(a, rhs)
const alias = x
const y = matmul(a, x, 2, 2, 1)
alias[1] = 8
y[0] = 9
print(x, y, a, rhs, linear(a, rhs))
const mixed = [1e16,1,-1e16]
print(total(mixed), stddev([1,2,3],1))
print(total([1e16,1,-1e16]), total([]), JSON.stringify(mixed))
const f = fft([0,1,0],[0,2,0])
const result = ifft(f.real,f.imag)
f.real[1] = 42
const r = result.real[1] - 1
const i = result.imag[1] - 2
print(result.real.length, result.imag.length, r*r < 1e-24, i*i < 1e-24)
try { errdefer print("cleanup"); print(total([i64(1)])) } catch (e) { print(e) }
try { print(linear([1,2,2,4],[3,6])) } catch (e) { print(e) }
try { print(fft([],[])) } catch (e) { print(e) }
print(total(x))
"#;
    p.write("main.jx", source);
    let expected = concat!(
        "[1, 8] [9, 5] [0, 1, 1, 2] [2, 5] [1, 2]\n",
        "1 1\n1 0 [1e16,1,-1e16]\n3 3 true true\ncleanup\n",
        "sum: i64 requires explicit f64 conversion\n",
        "solve: singular matrix\n",
        "fft: expected equal real and imaginary lengths in 1..65536\n9\n",
    );
    check_elf_only(&p.0, "main.jx", expected, "numeric");
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn standalone_shape_error_keeps_call_position_and_runs_cleanup() {
    let p = Project::new("numeric-standalone-error");
    let vm = p.run(
        r#"import {matmul as product} from "std.numeric"
defer print("done")
errdefer print("failed")
print(product([1],[1],2,1,1))
"#,
    );
    success(machine::compile(&p));
    fs::remove_file(p.0.join("main.jx")).unwrap();
    for out in [vm, p.app()] {
        file_tools::expect(
            out,
            1,
            "failed\ndone\n",
            "main.jx:4:7: matmul: matrix dimensions do not match array lengths\n",
        );
    }
}

#[test]
fn compensated_statistics_preserve_small_residuals_and_degrees_of_freedom() {
    let p = Project::new("numeric-statistics");
    let source = r#"
const large = [1e16, 1, -1e16]
print(sum(large),dot(large,[1,1,1]),sum([]),dot([],[]))
const values = [2,4,4,4,5,5,7,9]
print(mean(values),variance(values,0),stddev(values,0),variance([1,2,3],1))
print(variance([1e16,10000000000000002.0],0),variance([1e16,10000000000000002.0],1))
print(mean([1e308,1e308]) == 1e308, stddev([1e308,-1e308],0) == 1e308)
print(stddev([1e-300,-1e-300],0) == 1e-300, sum([f64(i64(5))]))
"#;
    assert_eq!(
        success(p.run(&format!("{IMPORT}{source}"))),
        "1 1 0 0\n5 4 2 1\n1 2\ntrue true\ntrue 5\n"
    );
}

#[test]
fn row_major_products_and_pivoting_leave_aliases_unchanged() {
    let p = Project::new("numeric-matrix");
    let source = r#"
const a = [1, 2, 3, 4, 5, 6]
const b = [7, 8, 9, 10, 11, 12]
print(matmul(a,b,2,3,2))
const square: i32[] = [0,1,1,2]
const copy = square
const rhs = [2,5]
const x = solve(square,rhs)
const c = matmul(square,copy,2,2,2)
print(x, c, matmul(copy,x,2,2,1))
c[0] = 42
x[1] = 9
print(square,copy,rhs)
"#;
    assert_eq!(
        success(p.run(&format!("{IMPORT}{source}"))),
        "[58, 64, 139, 154]\n[1, 2] [1, 2, 2, 5] [2, 5]\n[0, 1, 1, 2] [0, 1, 1, 2] [2, 5]\n"
    );
}

#[test]
fn complex_spectra_use_negative_phase_and_normalized_inverse() {
    let p = Project::new("numeric-spectrum");
    let source = r#"
const x = fft([0,1,0,0],[0,0,0,0])
print(x.real,x.imag)
print(ifft(x.real,x.imag).real)
const s = fft([2],[3])
print(s.real,s.imag)
for n in [3,31,64,97,127] {
    const a: f64[] = []
    const b: f64[] = []
    for i in 0..n { a.push(i==1 ? 1 : 0); b.push(i==1 ? 2 : 0) }
    const f = fft(a,b)
    const y = ifft(f.real,f.imag)
    print(f.real.length,f.imag.length,y.real[1],y.imag[1],dot(y.real,y.real),dot(y.imag,y.imag))
}
"#;
    let output = success(p.run(&format!("{IMPORT}{source}")));
    let mut lines = output.lines();
    assert_eq!(lines.next(), Some("[1, 0, -1, 0] [0, -1, 0, 1]"));
    assert_eq!(lines.next(), Some("[0, 1, 0, 0]"));
    assert_eq!(lines.next(), Some("[2] [3]"));
    for n in [3., 31., 64., 97., 127.] {
        let values: Vec<f64> = lines
            .next()
            .unwrap()
            .split_whitespace()
            .map(|v| v.parse().unwrap())
            .collect();
        assert_eq!(values.len(), 6);
        for (v, w) in values.into_iter().zip([n, n, 1., 2., 1., 4.]) {
            assert!((v - w).abs() < 5e-12, "{n} {v} {w}");
        }
    }
    assert!(lines.next().is_none());
}

// Direct sums, radix two and the chirp convolution share one table of roots.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn standalone_spectra_match_the_vm_in_every_digit() {
    let p = Project::new("numeric-spectrum-parity");
    let source = r#"
for n in [3,5,31,64,97,127,360,1024,4097,5000] {
    const a: f64[] = []
    const b: f64[] = []
    for i in 0..n { a.push(f64(i*7%29)/29-0.5); b.push(f64(i*5%23)/23-0.5) }
    const f = fft(a,b)
    const y = ifft(f.real,f.imag)
    print(n,f.real,f.imag,y.real,y.imag)
}
"#;
    let vm = success(p.run(&format!("{IMPORT}{source}")));
    success(machine::compile(&p));
    let app = success(p.app());
    assert_eq!(vm.lines().count(), 10);
    for (vm, app) in vm.lines().zip(app.lines()) {
        // The full spectra are too long for a useful failure message.
        let differ = vm.split(' ').zip(app.split(' ')).filter(|(v, a)| v != a);
        assert_eq!(
            differ.count(),
            0,
            "length {}",
            vm.split(' ').next().unwrap()
        );
    }
    assert!(vm == app);
}

#[test]
fn nonuniform_samples_support_endpoints_and_large_intervals() {
    let p = Project::new("numeric-grid");
    let source = r#"
const x = [-1,0,2,5]
const y = [-1,1,5,11]
print(trapezoid(x,y),interpolate(x,y,-1),interpolate(x,y,5),interpolate(x,y,0.5))
print(interpolate([-1e308,1e308],[-1e308,1e308],0),trapezoid([0,1],[1e308,1e308]) == 1e308)
"#;
    assert_eq!(
        success(p.run(&format!("{IMPORT}{source}"))),
        "30 -1 11 2\n0 true\n"
    );
}

#[test]
fn bad_shapes_domains_and_work_limits_stop_before_publication() {
    let p = Project::new("numeric-errors");
    for (expr, reason) in [
        ("mean([])", "nonempty sample"),
        ("dot([1],[])", "equal array lengths"),
        ("variance([],0)", "ddof"),
        ("variance([1],1)", "ddof"),
        ("stddev([2],-1)", "ddof"),
        ("stddev([2],0.0)", "ddof must be an i32"),
        ("sum([i64(2)])", "explicit f64 conversion"),
        ("sum([[1]])", "finite f64 or i32"),
        ("mean([0.0/0.0])", "finite f64 or i32"),
        ("sum([1e308,1e308])", "non-finite numeric result"),
        ("dot([1e308],[1e308])", "non-finite numeric result"),
        ("matmul([],[],0,1,1)", "positive i32"),
        (
            "matmul([],[],2147483647,2147483647,1)",
            "matrix size exceeds",
        ),
        ("matmul([],[],513,513,513)", "work limit"),
        ("matmul([1],[1],2,1,1)", "array lengths"),
        ("solve([1,2,2,4],[3,6])", "singular matrix"),
        ("solve([1,2],[1,2])", "n by n"),
        (
            "solve([1e308,1e308,1e308,-1e308],[1,2])",
            "non-finite matrix elimination",
        ),
        ("fft([],[])", "1..65536"),
        ("ifft([0],[0,1])", "equal real and imaginary"),
        ("interpolate([1,2],[4,5],3)", "outside the grid"),
        ("interpolate([0,0],[0,1],0)", "strictly increasing"),
        ("trapezoid([2,1],[0,1])", "strictly increasing"),
        ("sum(1)", "flat numeric array"),
        ("matmul([])", "expects five arguments"),
        ("sum(x: [1])", "does not accept named arguments"),
    ] {
        let out = p.run(&format!("{IMPORT}defer print(7)\nprint({expr})"));
        assert_eq!(out.stdout, b"7\n", "{expr}: {out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).starts_with("main.jx:3:7:"),
            "{expr}: {out:?}"
        );
        failure(out, reason);
    }
    failure(
        p.run(&format!(
            "{IMPORT}const x:i32[]=[]\nfor i in 0..65537 {{x.push(i)}}\nfft(x,x)"
        )),
        "1..65536",
    );
}
