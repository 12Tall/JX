//! rustc --edition=2024 -O tools/benchmark_numeric.rs -o target/bench-numeric
//! Benchmarks Rust kernels only. Both sides allocate their own output.
#[path = "../src/stdlib/numeric/matrix.rs"]
mod matrix;
#[path = "../src/stdlib/numeric/transform.rs"]
mod transform;

use std::{hint::black_box, time::Instant};

// The matrix kernel asks its parent module for CPU support.
fn avx2() -> bool {
    is_x86_feature_detected!("avx2")
}

fn median<T>(reps: usize, mut f: impl FnMut() -> T) -> f64 {
    black_box(f());
    let mut samples = [0.0; 9];
    for sample in &mut samples {
        let start = Instant::now();
        for _ in 0..reps {
            black_box(f());
        }
        *sample = start.elapsed().as_secs_f64() * 1e6 / reps as f64;
    }
    samples.sort_by(f64::total_cmp);
    samples[4]
}

fn values(n: usize, seed: u32) -> Vec<f64> {
    let mut x = seed;
    (0..n)
        .map(|_| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            x as f64 / u32::MAX as f64 - 0.5
        })
        .collect()
}

// Scalar O(n²) DFT with one precomputed period, no butterfly code.
fn direct(re: &[f64], im: &[f64]) -> (Vec<f64>, Vec<f64>) {
    let n = re.len();
    let roots: Vec<_> = (0..n)
        .map(|i| (-std::f64::consts::TAU * i as f64 / n as f64).sin_cos())
        .collect();
    (0..n)
        .map(|k| {
            let mut pair = (0.0, 0.0);
            let mut phase = 0;
            for j in 0..n {
                let (s, c) = roots[phase];
                pair.0 += re[j] * c - im[j] * s;
                pair.1 += re[j] * s + im[j] * c;
                phase += k;
                if phase >= n {
                    phase -= n;
                }
            }
            pair
        })
        .unzip()
}

fn main() {
    #[cfg(target_arch = "x86_64")]
    println!("avx2 available: {}", is_x86_feature_detected!("avx2"));
    println!("operation,size,reference_us,dispatch_us,ratio,max_abs");
    for n in [4, 8, 16, 31, 32, 64, 127, 128, 256, 257] {
        let a = values(n * n, 42);
        let b = values(n * n, 71);
        let reference = || {
            let mut c = vec![0.0; n * n];
            matrix::scalar(black_box(&a), black_box(&b), &mut c, n, n);
            c
        };
        let actual = || matrix::multiply(black_box(&a), black_box(&b), n, n, n).unwrap();
        assert!(
            reference()
                .iter()
                .zip(actual())
                .all(|(x, y)| x.to_bits() == y.to_bits())
        );
        let count = (4_000_000 / (n * n * n)).max(1);
        let t = median(count, reference);
        let u = median(count, actual);
        println!("matmul,{n},{t:.4},{u:.4},{:.3},0", t / u);
    }
    for n in [
        8, 15, 16, 31, 32, 33, 47, 49, 63, 64, 65, 83, 97, 127, 128, 129, 251, 256, 1009, 1024,
    ] {
        let a = values(n, 42);
        let b = values(n, 71);
        let reference = || direct(black_box(&a), black_box(&b));
        let actual = || transform::transform(black_box(&a), black_box(&b), false).unwrap();
        let (r, i) = reference();
        let (x, y) = actual();
        let err = r
            .iter()
            .chain(&i)
            .zip(x.iter().chain(&y))
            .map(|(v, w)| {
                assert!(w.is_finite());
                (v - w).abs()
            })
            .fold(0.0, f64::max);
        assert!(err <= 1e-12 * n as f64);
        let count = (100_000 / (n * n)).max(1);
        let t = median(count, reference);
        let u = median(count, actual);
        println!("fft,{n},{t:.4},{u:.4},{:.3},{err:.3e}", t / u);
    }
    assert_eq!(
        matrix::solve(vec![0., 1., 1., 2.], vec![2., 5.]).unwrap(),
        [1., 2.]
    );
}
