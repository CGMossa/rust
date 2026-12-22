//! One small function per behaviour the lens has to get right.
//! `examples/cases.rs` runs each of them on random inputs, and the lens must
//! reproduce every result bit for bit from its own expression graph.
pub mod history;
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

// --- for `--error`
/// Overflows long before the true result does.
pub fn naive_norm(x: f64, y: f64) -> f64 {
    (x * x + y * y).sqrt()
}
/// `(1 + x) - 1`: with `x` near 1e-10, about 6 of 16 digits survive.
pub fn there_and_back(x: f64) -> f64 {
    (1.0 + x) - 1.0
}

// --- for `--with`
pub fn lerp<
    T: Copy + std::ops::Add<Output = T> + std::ops::Sub<Output = T> + std::ops::Mul<Output = T>,
>(
    a: T,
    b: T,
    t: T,
) -> T {
    a + (b - a) * t
}
pub fn sum_of<const N: usize>(x: [f64; N]) -> f64 {
    let mut s = 0.0;
    for i in 0..N {
        s += x[i];
    }
    s
}

// --- structs of numbers as inputs, constants behind references
pub struct Normal {
    pub mean: f64,
    pub sd: f64,
}
impl Normal {
    pub fn log_density(&self, x: f64) -> f64 {
        let z = (x - self.mean) / self.sd;
        -0.5 * z * z - self.sd.ln()
    }
}
pub fn clamp_unit(x: f64) -> f64 {
    const LIMITS: &(f64, f64) = &(0.25, 0.75);
    if x < LIMITS.0 {
        LIMITS.0
    } else if x > LIMITS.1 {
        LIMITS.1
    } else {
        x
    }
}
/// Its many merged branches once kept the lens busy for minutes.
pub fn rectilinear(grids: &[&[f64]], vals: &[f64], x: &[&[f64]], out: &mut [f64]) -> bool {
    interpn::multilinear::rectilinear::interpn(grids, vals, x, out).is_ok()
}
const REFERENCE: Normal = Normal { mean: 0.5, sd: 2.0 };
pub fn standardized(x: f64) -> f64 {
    let r = REFERENCE;
    (x - r.mean) / r.sd
}
/// Calls itself twice, so opening the calls doubles the work at every level.
pub fn reflected(x: f64) -> f64 {
    if x < 0.5 { reflected(1.0 - x) / (x * reflected(x + 1.0)) } else { x.ln() }
}
fn power(x: f64, n: u32) -> f64 {
    if n == 0 { 1.0 } else { x * power(x, n - 1) }
}
pub fn cube(x: f64) -> f64 {
    power(x, 3)
}
const COEFFICIENTS: &[f64] = &[0.25, -1.5, 3.0];
static FACTORIALS: [f64; 80] = {
    let (mut t, mut i) = ([1.0; 80], 1);
    while i < 80 {
        t[i] = t[i - 1] * i as f64;
        i += 1;
    }
    t
};
pub fn horner_table(x: f64) -> f64 {
    COEFFICIENTS.iter().rev().fold(0.0, |acc, c| acc * x + c)
}
pub fn over_factorial(x: f64, n: usize) -> f64 {
    x / FACTORIALS[n]
}
pub fn tail(x: f64) -> f64 {
    (-x).exp()
}
pub fn logistic(x: f64) -> f64 {
    x.exp() / (1.0 + x.exp())
}
/// Takes about `x` rounds.
pub fn slow_sum(x: f64) -> f64 {
    let (mut s, mut k) = (0.0, 1.0);
    while k < x {
        s += 1.0 / k;
        k += 1.0;
    }
    s
}

// --- numbers kept as pairs, whose parts are used many times over
type Pair = (f64, f64);
fn two_sum(a: f64, b: f64) -> Pair {
    let s = a + b;
    let v = s - a;
    (s, (a - (s - v)) + (b - v))
}
fn pair_mul(a: Pair, b: Pair) -> Pair {
    let p = a.0 * b.0;
    two_sum(p, a.0.mul_add(b.0, -p) + a.0 * b.1 + a.1 * b.0 + a.1 * b.1)
}
fn pair_add(a: Pair, b: Pair) -> Pair {
    let (s, e) = two_sum(a.0, b.0);
    two_sum(s, e + a.1 + b.1)
}
fn pair_div(a: Pair, d: f64) -> Pair {
    let q = a.0 / d;
    two_sum(q, ((-q).mul_add(d, a.0) + a.1) / d)
}
fn pair_ratio(a: Pair, b: Pair) -> Pair {
    let q = a.0 / b.0;
    let p = pair_mul((q, 0.0), b);
    let r = pair_add(a, (-p.0, -p.1));
    pair_add((q, 0.0), ((r.0 + r.1) / b.0, 0.0))
}
pub fn pair_log(x: f64) -> f64 {
    let x = if x > 1.5 { x * 0.5 } else { x };
    let r = pair_ratio(pair_add((x, 0.0), (-1.0, 0.0)), pair_add((x, 0.0), (1.0, 0.0)));
    let r2 = pair_mul(r, r);
    let (mut term, mut sum) = (r, r);
    for i in 1..=24 {
        term = pair_mul(term, r2);
        sum = pair_add(sum, pair_div(term, f64::from(2 * i + 1)));
        if term.0.abs() <= f64::EPSILON * f64::EPSILON * sum.0.abs() {
            break;
        }
    }
    let s = pair_mul((2.0, 0.0), sum);
    s.0 + s.1
}
/// The same logarithm with its exponent, over the shape that once took the printer forever.
pub fn pair_log_full(value: f64) -> (f64, f64) {
    if value <= 0.0 || !value.is_finite() {
        return (value.ln(), 0.0);
    }
    if value == 1.0 {
        return (0.0, 0.0);
    }
    let (mut scaled, mut shift) = (value, 0_i32);
    if scaled < f64::MIN_POSITIVE {
        scaled *= 18_014_398_509_481_984.0;
        shift = -54;
    }
    let bits = scaled.to_bits();
    let mut exponent = ((bits >> 52) & 0x7ff) as i32 - 1023 + shift;
    let mut m = f64::from_bits((bits & 0x000f_ffff_ffff_ffff) | (1023_u64 << 52));
    if m > std::f64::consts::SQRT_2 {
        m *= 0.5;
        exponent += 1;
    }
    let r = pair_ratio(pair_add((m, 0.0), (-1.0, 0.0)), pair_add((m, 0.0), (1.0, 0.0)));
    let r2 = pair_mul(r, r);
    let (mut term, mut sum) = (r, r);
    for i in 1..=24 {
        term = pair_mul(term, r2);
        sum = pair_add(sum, pair_div(term, f64::from(2 * i + 1)));
        if term.0.abs() <= f64::EPSILON * f64::EPSILON * sum.0.abs() {
            break;
        }
    }
    let ln2 = (std::f64::consts::LN_2, 2.3190468138462996e-17);
    pair_add(pair_mul((f64::from(exponent), 0.0), ln2), pair_mul((2.0, 0.0), sum))
}
/// The third power is exact in the reference precision.
pub fn skew_term(x: f64, mean: f64) -> f64 {
    (x - mean).powi(3) / ((x - mean) * (x - mean)).powf(1.5)
}

// --- a function that calls itself for negative inputs, and needs to do so only once
fn tail_prob(z: f64, upper: bool) -> f64 {
    if z < 0.0 {
        if !upper {
            return -tail_prob(-z, false);
        }
        if z < -0.5 {
            return 2.0 - tail_prob(-z, true);
        }
        return 1.0 + tail_prob(-z, false);
    }
    let p = if z < 0.5 { z * 1.125 } else { 1.0 - (-z * z).exp() };
    if upper { 1.0 - p } else { p }
}
pub fn upper_tail(x: f64) -> f64 {
    tail_prob(x, true)
}
/// 3 for NaN only: `!(x < 1)` does not mean `x >= 1`.
pub fn side(x: f64) -> f64 {
    if x < 1.0 {
        if x < 2.0 { 1.0 } else { 9.0 }
    } else if x >= 0.5 {
        if -x > -0.5 { 9.0 } else { 2.0 }
    } else {
        3.0
    }
}

// --- for the search behind `--error`: bad inputs that random ones do not hit
/// `statrs` 55dfea2, `LogNormal::variance`.
pub fn log_normal_variance(location: f64, scale: f64) -> f64 {
    let s2 = scale * scale;
    (s2.exp() - 1.0) * (location + location + s2).exp()
}
/// Loses everything only where `a` and `b` nearly agree.
pub fn relative_gap(a: f64, b: f64) -> f64 {
    (a / b).ln()
}
/// As good as its inputs allow, also next to its root.
pub fn near_root(x: f64) -> f64 {
    x * x - 2.0
}

// --- the reference has to be right where values are tiny or exactly zero
pub fn bell(x: f64) -> f64 {
    ((-x * x) / 2.0).exp()
}
pub fn quantile_at_zero(p: f64, shape: f64) -> f64 {
    (-((-p).ln_1p() / 2.0)).powf(1.0 / shape)
}
pub fn zero_to_a_power(x: f64, scale: f64) -> f64 {
    1.0 / (1.0 + (x / scale).powf(1.5))
}
pub fn exact_zeros(x: f64) -> f64 {
    x.ln() + (x - 1.0).exp_m1() + (x - 1.0).sin() + x.log2() + x.acosh()
}
/// 0 in `f64` from about 19 on, but never exactly: 256 bits are not enough to see it either.
pub fn tail_of_tanh(x: f64) -> f64 {
    1.0 - x.tanh()
}
pub fn growth(x: f64) -> f64 {
    x.exp() - 1.0
}
/// Always minus infinity.
pub fn over_signed_zero(x: f64) -> f64 {
    1.0 / (-0.0 * x.abs())
}

// --- what can stop a calculation, and what it computes for nothing
pub fn trimmed_mean(xs: &[f64], skip: usize) -> f64 {
    assert!(skip < 4, "skip is too large");
    let n = xs.len() - skip;
    let mut s = 0.0;
    let mut i = skip;
    while i != xs.len() {
        s += xs[i];
        i += 1;
    }
    s / n as f64
}
/// The tax is computed and then forgotten.
pub fn unit_price(total: f64, count: f64, tax: f64) -> f64 {
    let with_tax = total * (1.0 + tax);
    let price = total / count;
    price
}
pub fn strict_ln(x: f64, strict: bool) -> f64 {
    if strict {
        assert!(x > 0.0, "x must be positive");
    }
    x.ln()
}
fn root(x: f64) -> Option<f64> {
    if x >= 0.0 { Some(x.sqrt()) } else { None }
}
pub fn must_have_a_root(x: f64) -> f64 {
    root(x).expect("x is negative")
}
pub fn average_step(range: f64, steps: u32) -> f64 {
    (range * 60.0) / (3600 / steps) as f64
}
/// The mean is right; the variance next to it goes nowhere.
pub fn mean_only(xs: &[f64]) -> f64 {
    let (mut s, mut squares) = (0.0, 0.0);
    for x in xs {
        s += x;
        squares += x * x;
    }
    s / xs.len() as f64
}
pub fn root_or_why(x: f64) -> Result<f64, &'static str> {
    if x < 0.0 { Err("negative") } else { Ok(x.sqrt()) }
}
/// The same index in two branches.
pub fn rectilinear2d_weights(w: &[f64; 4], i: usize, x: f64) -> f64 {
    if x > 0.0 { w[i] * x } else { w[i] - x }
}
/// Which function runs is not known here, so neither is what it uses.
pub fn through_a_pointer(f: fn(f64) -> f64, x: f64) -> f64 {
    let twice = x * 2.0;
    let bits = std::hint::black_box([twice; 2]).iter().map(|x| x.to_bits()).max();
    if bits.is_some() { f(x) } else { x }
}
/// `top` is used, but only through the `match`.
pub fn gap_above(xs: &[f64], x: f64) -> f64 {
    let top = xs.last();
    match top {
        Some(&t) => x - t,
        None => 0.0,
    }
}
/// Opening every call takes too long, but the outer formula must stay visible.
pub fn table_then_scale(grids: &[&[f64]], vals: &[f64], x: &[&[f64]], scale: f64) -> f64 {
    let mut out = [0.0];
    if interpn::multicubic::rectilinear::interpn(grids, vals, true, x, &mut out).is_err() {
        return f64::NAN;
    }
    out[0] * scale + 1.0
}
/// The calculation is in the two closures, not in rayon's thread pool.
pub fn both_halves(a: f64, b: f64) -> f64 {
    let (left, right) = rayon::join(|| a * 2.0, || b + 1.0);
    left - right
}
fn squared(v: f64) -> f64 {
    v * v
}
/// The lens makes up names like `t1` too, and must leave this one alone.
pub fn own_t1(a: f64, b: f64, c: f64) -> f64 {
    let t1 = squared(a * b + b * c + c * a - a * b * c + a / b + b / c + c / a);
    (t1 * t1 + 1.0) / (t1 + 2.0)
}
/// Most inputs never reach the table.
pub fn table_or_zero(grids: &[&[f64]], vals: &[f64], x: &[&[f64]], scale: f64) -> f64 {
    if scale > 1e-9 { scale * 0.5 } else { table_then_scale(grids, vals, x, scale) }
}
