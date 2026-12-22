//! One small function per behaviour the lens has to get right.
//! `examples/cases.rs` runs each of them on random inputs, and the lens must
//! reproduce every result bit for bit from its own expression graph.
use interpn::one_dim::linear::Linear1D;
use interpn::one_dim::{Interp1D, RegularGrid1D};

// --- a round trip split across functions
#[inline]
fn normalize(v: f64, scale: f64) -> f64 {
    v / scale
}
fn step(x: f64, delta: f64, scale: f64) -> f64 {
    x + normalize(delta, scale)
}
pub fn update(x: f64, delta: f64, scale: f64) -> f64 {
    step(x, delta, scale) * scale
}

// --- a loop with one exit
fn residual(x: f64, c: f64) -> f64 {
    x * x - c
}
pub fn sqrt_newton(c: f64) -> f64 {
    let mut x = c;
    while residual(x, c).abs() > 1e-9 * c {
        x = 0.5 * (x + c / x);
    }
    x
}

// --- a loop with several exits: converged, stuck, or out of iterations
pub fn newton_capped(c: f64, max_iter: usize) -> f64 {
    let mut x = c;
    for _ in 0..max_iter {
        let next = 0.5 * (x + c / x);
        if (next - x).abs() < 1e-12 {
            return next;
        }
        if next == 0.0 {
            return -1.0;
        }
        x = next;
    }
    f64::NAN
}

// --- branches inside a loop
pub fn bisect(c: f64) -> f64 {
    let (mut lo, mut hi) = (0.0, c + 1.0);
    while hi - lo > 1e-6 {
        let mid = 0.5 * (lo + hi);
        if mid * mid < c { lo = mid } else { hi = mid }
    }
    0.5 * (lo + hi)
}

// --- slices, iterators and closures
fn mean(xs: &[f64]) -> f64 {
    xs.iter().sum::<f64>() / xs.len() as f64
}
fn variance(xs: &[f64]) -> f64 {
    let m = mean(xs);
    xs.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / (xs.len() - 1) as f64
}
pub fn std_dev(xs: &[f64]) -> f64 {
    variance(xs).sqrt()
}
pub fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
pub fn horner(coeffs: &[f64], x: f64) -> f64 {
    coeffs.iter().rev().fold(0.0, |acc, c| acc * x + c)
}
pub fn sum_f32(xs: &[f32]) -> f32 {
    let mut s = 0.0;
    for x in xs {
        s += *x * 0.1;
    }
    s
}

// --- results written through `&mut`
pub fn cumsum(xs: &[f64], out: &mut [f64]) {
    let mut acc = 0.0;
    for i in 0..xs.len() {
        acc += xs[i];
        out[i] = acc;
    }
}
fn rescale(v: &mut [f64; 3], s: f64) {
    v[0] /= s;
    v[1] /= s;
    v[2] /= s;
}
pub fn rescaled_sum(a: f64, b: f64, c: f64, s: f64) -> f64 {
    let mut v = [a, b, c];
    rescale(&mut v, s);
    v[0] + v[1] + v[2]
}

// --- fixed-size arrays and nested constant loops
pub fn trace_of_product(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> f64 {
    let mut t = 0.0;
    for i in 0..3 {
        for k in 0..3 {
            t += a[i][k] * b[k][i];
        }
    }
    t
}
// --- nested loops with symbolic bounds
pub fn pair_energy(xs: &[f64]) -> f64 {
    let mut e = 0.0;
    for i in 0..xs.len() {
        for j in 0..i {
            e += 1.0 / (xs[i] - xs[j]).abs();
        }
    }
    e
}

// --- a real library
pub fn linear1d(start: f64, step: f64, vals: &[f64], x: f64) -> f64 {
    let Ok(g) = RegularGrid1D::new(start, step, vals) else { return f64::NAN };
    Linear1D::new(g).eval_one(x).unwrap_or(f64::NAN)
}
pub fn multilinear2d(starts: [f64; 2], steps: [f64; 2], vals: &[f64], x: [f64; 2]) -> f64 {
    let Ok(g) = interpn::MultilinearRegular::<'_, f64, 2>::new([4, 5], starts, steps, vals) else {
        return f64::NAN;
    };
    g.interp_one(x).unwrap_or(f64::NAN)
}

// --- `f64::asinh` as the standard library shipped it, copied from its git history
/// Before 730f7366bba (2020): cancels for large negative `x`.
pub fn asinh_2019(x: f64) -> f64 {
    if x == f64::NEG_INFINITY {
        f64::NEG_INFINITY
    } else {
        (x + ((x * x) + 1.0).sqrt()).ln().copysign(x)
    }
}
/// Before 26b23f4a378 (2022): loses digits near zero.
pub fn asinh_2020(x: f64) -> f64 {
    (x.abs() + ((x * x) + 1.0).sqrt()).ln().copysign(x)
}
/// After 26b23f4a378: the fix. Nothing here should be flagged.
pub fn asinh_2022(x: f64) -> f64 {
    let ax = x.abs();
    let ix = 1.0 / ax;
    (ax + (ax / (f64::hypot(1.0, ix) + ix))).ln_1p().copysign(x)
}
