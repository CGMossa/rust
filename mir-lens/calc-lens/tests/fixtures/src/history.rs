//! Accuracy bugs that were found and fixed in published Rust code, reduced to their formula.
//! `x_old` is the formula before the fix named above it, `x_new` the one after.
use std::f32::consts::PI;

/// rust-lang/rust 26b23f4a378
pub fn acosh_old(x: f64) -> f64 {
    (x + ((x * x) - 1.0).sqrt()).ln()
}
pub fn acosh_new(x: f64) -> f64 {
    (x + ((x - 1.0).sqrt() * (x + 1.0).sqrt())).ln()
}

/// rust-lang/rust e34c31bf02e
pub fn to_degrees_old(x: f32) -> f32 {
    x * (180.0f32 / PI)
}
pub fn to_degrees_new(x: f32) -> f32 {
    const PIS_IN_180: f32 = 57.2957795130823208767981548141051703_f32;
    x * PIS_IN_180
}

/// featrs/featrs#516, for `x >= 0` and `lambda != 0`
pub fn yeo_johnson_old(x: f64, lambda: f64) -> f64 {
    ((x + 1.0).powf(lambda) - 1.0) / lambda
}
pub fn yeo_johnson_new(x: f64, lambda: f64) -> f64 {
    (lambda * x.ln_1p()).exp_m1() / lambda
}

/// amin-abouee/apex-solver#88, three loss functions
pub fn l1_loss_old(s: f64) -> f64 {
    let eps = 1e-8f64;
    2.0 * ((s + eps).sqrt() - eps.sqrt())
}
pub fn l1_loss_new(s: f64) -> f64 {
    let eps = 1e-8f64;
    2.0 * s / ((s + eps).sqrt() + eps.sqrt())
}
pub fn cauchy_loss_old(s: f64, scale: f64) -> f64 {
    let c = 1.0 / (scale * scale);
    scale * scale * (1.0 + s * c).ln()
}
pub fn cauchy_loss_new(s: f64, scale: f64) -> f64 {
    let c = 1.0 / (scale * scale);
    scale * scale * (s * c).ln_1p()
}
pub fn welsch_loss_old(s: f64, scale: f64) -> f64 {
    let c = 1.0 / (scale * scale);
    (scale * scale / 2.0) * (1.0 - (-s * c).exp())
}
pub fn welsch_loss_new(s: f64, scale: f64) -> f64 {
    let c = 1.0 / (scale * scale);
    -0.5 * (scale * scale) * (-s * c).exp_m1()
}

/// Memorithm/scirust#1577, a distribution function and its inverse
pub fn weibull_cdf_old(x: f64, scale: f64, shape: f64) -> f64 {
    1.0 - (-(x / scale).powf(shape)).exp()
}
pub fn weibull_cdf_new(x: f64, scale: f64, shape: f64) -> f64 {
    -(-(x / scale).powf(shape)).exp_m1()
}
pub fn rayleigh_quantile_old(p: f64, sigma: f64) -> f64 {
    sigma * (-2.0 * (1.0 - p).ln()).sqrt()
}
pub fn rayleigh_quantile_new(p: f64, sigma: f64) -> f64 {
    sigma * (-2.0 * (-p).ln_1p()).sqrt()
}

/// Harrison-Booth/gridcraft#2, the payment on a loan, for a positive rate
pub fn pmt_old(rate: f64, nper: f64, pv: f64) -> f64 {
    let p = (1.0 + rate).powf(nper);
    -(rate * (pv * p)) / (p - 1.0)
}
pub fn pmt_new(rate: f64, nper: f64, pv: f64) -> f64 {
    let m = (nper * rate.ln_1p()).exp_m1();
    -(pv + pv / m) * rate
}

/// jorenham/xsf-rust#1240, the first of three results, for `a` the largest input
pub fn log_softmax_old(a: f64, b: f64, c: f64) -> f64 {
    let (b, c) = (b - a, c - a);
    -(1.0 + b.exp() + c.exp()).ln()
}
pub fn log_softmax_new(a: f64, b: f64, c: f64) -> f64 {
    let (b, c) = (b - a, c - a);
    -(b.exp() + c.exp()).ln_1p()
}
