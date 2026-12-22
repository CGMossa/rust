//! Measures rounding error: every float is computed a second time with hundreds of bits,
//! next to the ordinary value and along the same branches.
use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;

use astro_float::{BigFloat, Consts, NAN, RoundingMode};

use crate::Opts;
use crate::eval::{Machine, X, parse};
use crate::expr::*;
use crate::walk::Calc;

const RM: RoundingMode = RoundingMode::ToEven;
/// For functions: correct rounding would retry forever where the result is exact, as in `4^1.5`.
const FREE: RoundingMode = RoundingMode::None;
const START_BITS: usize = 256;
/// Enough to add the largest and the smallest `f64` exactly.
const MAX_BITS: usize = 4096;
/// Fewer digits lost than this is ordinary rounding.
const NOTABLE: f64 = 3.0;

/// High-precision arithmetic that notices when its precision may not be enough.
pub struct Exact {
    p: usize,
    cc: Consts,
    pub short: bool,
}
impl Exact {
    fn new(p: usize) -> Exact {
        Exact { p, cc: Consts::new().expect("constants cache"), short: false }
    }
    pub fn lit(&self, l: Lit) -> Option<BigFloat> {
        Some(match l {
            Lit::F64(f) => BigFloat::from_f64(f, self.p),
            Lit::F32(f) => BigFloat::from_f32(f, self.p),
            Lit::Int(i) => BigFloat::from_i128(i, self.p),
            Lit::Bool(_) => return None,
        })
    }
    /// A constant of the source that is a rounded π, e, ln 2, ... means the real one.
    pub fn constant(&mut self, l: Lit) -> Option<BigFloat> {
        use std::f64::consts as c;
        let (p, near) = (self.p, |x: f64| match l {
            Lit::F64(f) => f.abs() == x,
            Lit::F32(f) => f.abs() == x as f32,
            _ => false,
        });
        let int = |i: f64| BigFloat::from_f64(i, p);
        let mut found = None;
        for (x, over) in [
            (c::PI, 1.0),
            (c::TAU, 0.5),
            (c::FRAC_PI_2, 2.0),
            (c::FRAC_PI_3, 3.0),
            (c::FRAC_PI_4, 4.0),
            (c::FRAC_PI_6, 6.0),
            (c::FRAC_PI_8, 8.0),
            (c::PI / 180.0, 180.0),
        ] {
            if near(x) {
                found = Some(self.cc.pi(p, RM).div(&int(over), p, RM))
            }
        }
        for (x, times) in [(c::FRAC_1_PI, 1.0), (c::FRAC_2_PI, 2.0), (180.0 / c::PI, 180.0)] {
            if near(x) {
                found = Some(int(times).div(&self.cc.pi(p, RM), p, RM))
            }
        }
        if near(c::E) {
            found = Some(self.cc.e(p, RM))
        }
        if near(c::LN_2) {
            found = Some(self.cc.ln_2(p, RM))
        }
        if near(c::LN_10) {
            found = Some(self.cc.ln_10(p, RM))
        }
        if near(c::SQRT_2) {
            found = Some(int(2.0).sqrt(p, RM))
        }
        if near(c::FRAC_1_SQRT_2) {
            found = Some(int(0.5).sqrt(p, RM))
        }
        let negative = matches!(l, Lit::F64(f) if f < 0.0) || matches!(l, Lit::F32(f) if f < 0.0);
        found.map(|x| if negative { x.neg() } else { x })
    }
    fn add(&mut self, a: &BigFloat, b: &BigFloat) -> BigFloat {
        let r = a.add(b, self.p, RM);
        let (Some(x), Some(y)) = (a.exponent(), b.exponent()) else { return r };
        if a.is_zero() || b.is_zero() {
            return r;
        }
        let room = self.p as i64 - 64;
        // The smaller operand is partly rounded away.
        if (x as i64 - y as i64).abs() > room {
            self.short = true
        }
        // Nearly everything cancelled: what is left may be rounding error of this arithmetic.
        if !r.is_zero() && x.max(y) as i64 - r.exponent().unwrap_or(0) as i64 > room {
            if self.p < MAX_BITS { self.short = true } else { return BigFloat::new(self.p) }
        }
        r
    }
    fn mul(&self, a: &BigFloat, b: &BigFloat) -> BigFloat {
        a.mul(b, self.p, RM)
    }
    fn div(&self, a: &BigFloat, b: &BigFloat) -> BigFloat {
        a.div(b, self.p, RM)
    }
    fn one(&self) -> BigFloat {
        BigFloat::from_f64(1.0, self.p)
    }
    /// `exp(x) - 1` and `ln(1 + x)` near 0 need as many extra bits as `x` has leading zeros.
    fn near_zero(&self, x: &BigFloat) -> usize {
        self.p + x.exponent().map_or(0, |e| (-(e as i64)).clamp(0, MAX_BITS as i64)) as usize
    }
    /// `None`: no rule for this operation.
    pub fn apply(&mut self, op: &str, x: &[BigFloat]) -> Option<BigFloat> {
        let r = self.rule(op, x)?;
        Some(match op {
            "+" | "-" | "*" | "/" | "sqrt" | "mul_add" => r,
            _ => self.snap(r),
        })
    }
    /// Functions are computed to a few units in the last place. A result that close to a short
    /// number is that number: `log2(8) - 3` is 0.
    fn snap(&self, x: BigFloat) -> BigFloat {
        if x.is_nan() || x.is_inf() || x.is_zero() {
            return x;
        }
        let mut short = x.clone();
        if short.set_precision(self.p - 64, RM).is_err() {
            return x;
        }
        let off = x.sub(&short, self.p, RM);
        if off.is_zero() || log2(&off) < log2(&x) - (self.p - 8) as f64 { short } else { x }
    }
    fn rule(&mut self, op: &str, x: &[BigFloat]) -> Option<BigFloat> {
        let p = self.p;
        Some(match (op, x) {
            ("+", [a, b]) => self.add(a, b),
            ("-", [a, b]) => self.add(a, &b.neg()),
            ("*", [a, b]) => self.mul(a, b),
            ("/", [a, b]) => self.div(a, b),
            ("%", [a, b]) => a.rem(b),
            ("neg", [a]) => a.neg(),
            ("as", [a]) => a.clone(),
            ("abs", [a]) => a.abs(),
            ("sqrt", [a]) => a.sqrt(p, RM),
            ("cbrt", [a]) => a.cbrt(p, RM),
            ("exp", [a]) => a.exp(p, FREE, &mut self.cc),
            ("exp_m1", [a]) => {
                let q = self.near_zero(a);
                a.exp(q, FREE, &mut self.cc).sub(&self.one(), q, RM)
            }
            ("ln", [a]) => a.ln(p, FREE, &mut self.cc),
            ("ln_1p", [a]) => {
                let q = self.near_zero(a);
                self.one().add(a, q, RM).ln(q, FREE, &mut self.cc)
            }
            ("log2", [a]) => a.log2(p, FREE, &mut self.cc),
            ("log10", [a]) => a.log10(p, FREE, &mut self.cc),
            ("sin", [a]) => a.sin(p, FREE, &mut self.cc),
            ("cos", [a]) => a.cos(p, FREE, &mut self.cc),
            ("tan", [a]) => a.tan(p, FREE, &mut self.cc),
            ("asin", [a]) => a.asin(p, FREE, &mut self.cc),
            ("acos", [a]) => a.acos(p, FREE, &mut self.cc),
            ("atan", [a]) => a.atan(p, FREE, &mut self.cc),
            ("sinh", [a]) => a.sinh(p, FREE, &mut self.cc),
            ("cosh", [a]) => a.cosh(p, FREE, &mut self.cc),
            ("tanh", [a]) => a.tanh(p, FREE, &mut self.cc),
            ("asinh", [a]) => a.asinh(p, FREE, &mut self.cc),
            ("acosh", [a]) => a.acosh(p, FREE, &mut self.cc),
            ("atanh", [a]) => a.atanh(p, FREE, &mut self.cc),
            ("hypot", [a, b]) => {
                let s = self.mul(a, a).add(&self.mul(b, b), p, RM);
                s.sqrt(p, RM)
            }
            ("copysign", [a, b]) => {
                if a.is_negative() == b.is_negative() {
                    a.clone()
                } else {
                    a.neg()
                }
            }
            ("mul_add", [a, b, c]) => {
                let m = self.mul(a, b);
                self.add(&m, c)
            }
            ("powf" | "powi", [a, b]) => {
                let is_whole = b.fract().is_zero();
                // By multiplication where possible: that is exact for as long as the bits suffice.
                let r = if let Some(n) = whole(b) {
                    let r = a.abs().powi(n, p, RM);
                    if b.is_negative() { self.one().div(&r, p, RM) } else { r }
                } else {
                    a.abs().pow(b, p, FREE, &mut self.cc)
                };
                match a.is_negative() {
                    true if !is_whole => NAN,
                    true if !b.div(&BigFloat::from_f64(2.0, p), p, RM).fract().is_zero() => r.neg(),
                    _ => r,
                }
            }
            _ => return None,
        })
    }
}

/// The whole number `b`, if it is at most 1000 in size.
fn whole(b: &BigFloat) -> Option<usize> {
    if b.is_nan() || b.is_inf() || !b.fract().is_zero() {
        return None;
    }
    if b.is_zero() {
        return Some(0);
    }
    let n = 2f64.powf(log2(b)).round();
    (n <= 1000.0).then_some(n as usize)
}
/// log2 of |x|, for finite nonzero `x`.
fn log2(x: &BigFloat) -> f64 {
    let (m, _, _, e, _) = x.as_raw_parts().expect("finite");
    e as f64 + (*m.last().unwrap() as f64 / 2f64.powi(64)).log2()
}
fn cap(l: Lit) -> f64 {
    if matches!(l, Lit::F32(_)) { 7.2 } else { 16.0 }
}
/// Correct decimal digits of `got`, at most as many as the type can hold.
/// Whether the true value does not fit the format and `got` is what the format has for it:
/// an infinity, or zero or a subnormal next to it. That is the right answer, not a loss.
fn out_of_range(got: Lit, exact: &BigFloat) -> bool {
    let (g, infinite, max, min, step) = match got {
        Lit::F64(f) => (BigFloat::from_f64(f, MAX_BITS), f.is_infinite(), 1024.0, -1022.0, -1074.0),
        Lit::F32(f) => (BigFloat::from_f32(f, MAX_BITS), f.is_infinite(), 128.0, -126.0, -149.0),
        _ => return false,
    };
    if g.is_nan() || exact.is_nan() || exact.is_zero() {
        return false;
    }
    if infinite || exact.is_inf() {
        let large = exact.is_inf() || log2(exact) >= max;
        return infinite && large && g.is_negative() == exact.is_negative();
    }
    let err = g.sub(exact, MAX_BITS, RM);
    log2(exact) < min && (err.is_zero() || log2(&err) <= step)
}
pub fn digits(got: Lit, exact: &BigFloat) -> f64 {
    let g = match got {
        Lit::F64(f) => BigFloat::from_f64(f, MAX_BITS),
        Lit::F32(f) => BigFloat::from_f32(f, MAX_BITS),
        _ => return 16.0,
    };
    if g.is_nan() || exact.is_nan() {
        return if g.is_nan() && exact.is_nan() { cap(got) } else { 0.0 };
    }
    if g.cmp(exact) == Some(0) || out_of_range(got, exact) {
        return cap(got);
    }
    if g.is_inf() || exact.is_inf() || exact.is_zero() {
        return 0.0;
    }
    let err = g.sub(exact, MAX_BITS, RM);
    ((log2(exact) - log2(&err)) * std::f64::consts::LOG10_2).clamp(0.0, cap(got))
}

/// Rounds of loops that one input may take when measuring.
pub const ROUNDS: usize = 20_000;
/// Work for all inputs of one function, in additions of 256 bits. It takes some ten seconds.
const WORK: usize = 20_000_000;
pub const TOO_LONG: &str = "too many iterations";
thread_local! { static WORK_LEFT: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) } }
fn work(n: usize) -> bool {
    let left = WORK_LEFT.get();
    WORK_LEFT.set(left.saturating_sub(n));
    left > n
}
/// Counts one round of a loop; false when no work is left.
pub fn round() -> bool {
    work(20)
}
/// The cost of `op` with `p` bits.
fn cost(op: &str, p: usize) -> usize {
    let one = match op {
        "+" | "-" | "*" | "neg" | "abs" | "mul_add" => 1,
        "/" | "sqrt" => 4,
        _ => 150,
    };
    one * (p / START_BITS).pow(2).max(1)
}

#[derive(Clone, Copy)]
pub struct Stat {
    pub digits: f64,
    /// Digits lost by this operation alone: its result against its least accurate argument.
    pub drop: f64,
    pub flips: usize,
    /// Runs in which it left the range of the format, although its arguments were inside.
    pub range: usize,
}
impl Stat {
    const FINE: Stat = Stat { digits: f64::INFINITY, drop: 0.0, flips: 0, range: 0 };
    fn worse(&mut self, s: &Stat) {
        self.digits = self.digits.min(s.digits);
        self.drop = self.drop.max(s.drop);
    }
}
pub type Stats = HashMap<*const E, Stat>;

/// The part of the evaluator that follows the exact values.
pub struct Shadow {
    pub exact: Exact,
    pub stats: Stats,
}
impl Shadow {
    pub fn seen(&mut self, v: &V, l: Lit, x: &BigFloat) {
        let d = digits(l, x);
        self.stats.entry(Rc::as_ptr(v)).or_insert(Stat::FINE).worse(&Stat {
            digits: d,
            drop: 0.0,
            flips: 0,
            range: 0,
        });
    }
    fn flip(&mut self, v: &V) {
        self.stats.entry(Rc::as_ptr(v)).or_insert(Stat::FINE).flips = 1;
    }
    /// `v` was computed as `op(args) = plain`; adds the exact value if that is a float.
    pub fn follow(&mut self, v: &V, op: &str, args: &[X], plain: X) -> Result<X, String> {
        let X::N(l) = plain else { return Ok(plain) };
        let mut lits = vec![];
        let mut big = vec![];
        for a in args {
            let (n, x) = match a {
                X::N(n) => (*n, self.exact.lit(*n)),
                X::S(n, x) => (*n, Some((**x).clone())),
                _ => return Ok(plain),
            };
            let Some(x) = x else { return Ok(plain) };
            lits.push(n);
            big.push(x);
        }
        let float = matches!(l, Lit::F64(_) | Lit::F32(_));
        match op {
            // Decisions: the exact computation follows the program, and we record where it would not have.
            "==" | "!=" | "<" | "<=" | ">" | ">=" => {
                let c = big[0].cmp(&big[1]).map(|c| c.cmp(&0));
                let e = match op {
                    "==" => c == Some(Ordering::Equal),
                    "!=" => c != Some(Ordering::Equal),
                    "<" => c == Some(Ordering::Less),
                    "<=" => matches!(c, Some(Ordering::Less | Ordering::Equal)),
                    ">" => c == Some(Ordering::Greater),
                    _ => matches!(c, Some(Ordering::Greater | Ordering::Equal)),
                };
                if !matches!(l, Lit::Bool(b) if b == e) {
                    self.flip(v)
                }
                return Ok(plain);
            }
            "floor" | "ceil" | "round" | "trunc" | "float_to_int_unchecked" => {
                let x = &big[0];
                let e = match op {
                    "floor" => x.floor(),
                    "ceil" => x.ceil(),
                    // Halfway cases go away from zero.
                    "round" => {
                        let half = BigFloat::from_f64(0.5, self.exact.p);
                        let r = x.abs().add(&half, self.exact.p, RM).floor();
                        if x.is_negative() { r.neg() } else { r }
                    }
                    _ => x.int(),
                };
                if self.exact.lit(l).is_some_and(|l| l.cmp(&e) != Some(0)) {
                    self.flip(v)
                }
                return Ok(plain);
            }
            "max" | "min" => {
                let first = matches!((l, lits[0]), (Lit::F64(a), Lit::F64(b)) if a == b)
                    || matches!((l, lits[0]), (Lit::F32(a), Lit::F32(b)) if a == b);
                return Ok(if float {
                    X::S(l, Rc::new(big.swap_remove(!first as usize)))
                } else {
                    plain
                });
            }
            _ if !float => return Ok(plain),
            _ => {}
        }
        if !work(cost(op, self.exact.p)) {
            return Err(TOO_LONG.into());
        }
        let x = self.exact.apply(op, &big).ok_or_else(|| format!("no exact rule for {op}"))?;
        let before = lits.iter().zip(&big).map(|(l, b)| digits(*l, b)).fold(cap(l), f64::min);
        // Whatever goes wrong after an overflow is the overflow's fault.
        let outside = lits.iter().zip(&big).any(|(l, b)| out_of_range(*l, b));
        let drop = if outside { 0.0 } else { before - digits(l, &x) };
        let s = self.stats.entry(Rc::as_ptr(v)).or_insert(Stat::FINE);
        s.worse(&Stat { drop, ..Stat::FINE });
        s.range |= (!outside && out_of_range(l, &x)) as usize;
        Ok(X::S(l, Rc::new(x)))
    }
}

/// What the printer shows.
pub struct Measured {
    pub stats: Stats,
    pub summary: Vec<String>,
    /// Fewest correct digits of the result, and how many its format has.
    pub worst: Option<(f64, f64)>,
}

struct Run {
    out: Vec<X>,
    stats: Stats,
}
fn run(calc: &Calc, args: &[X]) -> Result<Run, String> {
    let mut p = START_BITS;
    loop {
        let shadow = Shadow { exact: Exact::new(p), stats: HashMap::new() };
        let mut m = Machine::new(calc, args.to_vec(), Some(shadow));
        let mut out = vec![];
        for v in std::iter::once(&calc.result).chain(calc.outs.iter().map(|(_, v)| v)) {
            out.push(m.eval(v)?)
        }
        let shadow = m.shadow.unwrap();
        if !shadow.exact.short || p >= MAX_BITS {
            return Ok(Run { out, stats: shadow.stats });
        }
        p *= 4;
    }
}
fn floats(x: &X, f: &mut dyn FnMut(Lit, &BigFloat)) {
    match x {
        X::S(l, x) => f(*l, x),
        X::N(l @ (Lit::F64(_) | Lit::F32(_))) => f(*l, &Exact::new(START_BITS).lit(*l).unwrap()),
        X::N(_) => {}
        X::Arr(v) | X::Agg(_, v) => v.iter().for_each(|x| floats(x, f)),
    }
}
fn worst(out: &[X]) -> f64 {
    let mut d = 16f64;
    out.iter().for_each(|x| floats(x, &mut |l, x| d = d.min(digits(l, x))));
    d
}
fn is_nan(out: &[X]) -> bool {
    let (mut n, mut nan) = (0, 0);
    out.iter().for_each(|x| {
        floats(x, &mut |l, _| {
            n += 1;
            nan += matches!(l, Lit::F64(f) if f.is_nan()) as usize
                + matches!(l, Lit::F32(f) if f.is_nan()) as usize
        })
    });
    n > 0 && n == nan
}

// ---- inputs
struct Rng(u64);
impl Rng {
    fn unit(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    /// Evenly over the exponents if the range spans several, else evenly over the values.
    fn within(&mut self, (lo, hi): (f64, f64)) -> f64 {
        let (a, b) = (lo.abs().min(hi.abs()), lo.abs().max(hi.abs()));
        if lo * hi > 0.0 && b / a > 100.0 {
            return (a.ln() + (b.ln() - a.ln()) * self.unit()).exp().copysign(lo);
        }
        lo + (hi - lo) * self.unit()
    }
    fn any(&mut self) -> f64 {
        if self.unit() < 0.5 {
            self.within((-10.0, 10.0))
        } else {
            self.within((1e-8, 1e8)).copysign(self.unit() - 0.5)
        }
    }
    fn float(&mut self, range: Option<(f64, f64)>) -> f64 {
        match range {
            Some(x) => self.within(x),
            None => self.any(),
        }
    }
    fn whole(&mut self, (lo, hi): (f64, f64)) -> i128 {
        (lo + ((hi - lo + 1.0) * self.unit()).floor()) as i128
    }
}
fn sample(name: &str, s: &Shape, opts: &Opts, r: &mut Rng) -> Result<X, String> {
    let range = |n: &str| opts.ranges.iter().find(|x| x.0 == n).map(|x| (x.1, x.2));
    Ok(match s {
        Shape::F64 => X::N(Lit::F64(r.float(range(name)))),
        Shape::F32 => X::N(Lit::F32(r.float(range(name)) as f32)),
        Shape::Int(signed) => X::N(Lit::Int(
            r.whole(range(name).unwrap_or((if *signed { -12.0 } else { 0.0 }, 12.0))),
        )),
        Shape::Bool => X::N(Lit::Bool(r.unit() < 0.5)),
        Shape::Array(e, n) => {
            let n = n.unwrap_or_else(|| {
                r.whole(range(&format!("len({name})")).unwrap_or((2.0, 12.0))) as usize
            });
            X::Arr(Rc::new((0..n).map(|_| sample(name, e, opts, r)).collect::<Result<_, _>>()?))
        }
        Shape::Struct(f) => X::Agg(
            0,
            Rc::new(
                f.iter()
                    .map(|(n, s)| sample(&format!("{name}.{n}"), s, opts, r))
                    .collect::<Result<_, _>>()?,
            ),
        ),
        Shape::Other(t) => {
            return Err(format!(
                "cannot make up a value for `{name}: {t}`; wrap the function in one that takes numbers"
            ));
        }
    })
}
fn show(x: &X) -> String {
    match x {
        X::N(Lit::F64(f)) if *f != 0.0 && !(1e-3..1e6).contains(&f.abs()) => format!("{f:e}"),
        X::N(Lit::F64(f)) | X::S(Lit::F64(f), _) => f.to_string(),
        X::N(Lit::F32(f)) | X::S(Lit::F32(f), _) => f.to_string(),
        X::N(Lit::Int(i)) | X::S(Lit::Int(i), _) => i.to_string(),
        X::N(Lit::Bool(b)) | X::S(Lit::Bool(b), _) => b.to_string(),
        X::Arr(v) if v.len() > 8 => {
            let first: Vec<String> = v[..6].iter().map(show).collect();
            format!("[{}, … {} values]", first.join(", "), v.len())
        }
        X::Arr(v) | X::Agg(_, v) => {
            format!("[{}]", v.iter().map(show).collect::<Vec<_>>().join(", "))
        }
    }
}
/// Every version of `args` with one float moved to its neighbour.
fn neighbours(args: &[X]) -> Vec<Vec<X>> {
    fn paths(x: &X, at: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        match x {
            X::N(Lit::F64(_) | Lit::F32(_)) => out.push(at.clone()),
            X::Arr(v) | X::Agg(_, v) => {
                for (i, x) in v.iter().enumerate() {
                    at.push(i);
                    paths(x, at, out);
                    at.pop();
                }
            }
            _ => {}
        }
    }
    fn nudge(x: &mut X, path: &[usize]) {
        match x {
            X::N(Lit::F64(f)) => *f = f.next_up(),
            X::N(Lit::F32(f)) => *f = f.next_up(),
            X::Arr(v) | X::Agg(_, v) => nudge(&mut Rc::make_mut(v)[path[0]], &path[1..]),
            _ => {}
        }
    }
    let mut all = vec![];
    paths(&X::Arr(Rc::new(args.to_vec())), &mut vec![], &mut all);
    all.into_iter()
        .take(64)
        .map(|p| {
            let mut a = args.to_vec();
            nudge(&mut a[p[0]], &p[1..]);
            a
        })
        .collect()
}
/// Digits that would remain if every step were exact but the inputs had been rounded once.
fn conditioning(calc: &Calc, args: &[X], base: &[X]) -> Option<f64> {
    let values = |out: &[X]| {
        let mut v = vec![];
        out.iter().for_each(|x| floats(x, &mut |_, x| v.push(x.clone())));
        v
    };
    let base = values(base);
    let mut moved = vec![0f64; base.len()];
    for a in neighbours(args) {
        for (i, x) in values(&run(calc, &a).ok()?.out).iter().enumerate().take(base.len()) {
            let d = x.sub(&base[i], MAX_BITS, RM);
            if !d.is_zero() && !d.is_nan() && !base[i].is_zero() && !d.is_inf() {
                // A neighbour is a whole step away; rounding moves a value by at most half of one.
                moved[i] += 2f64.powf(log2(&d) - log2(&base[i])) / 2.0
            }
        }
    }
    let m = moved.into_iter().fold(0.0, f64::max);
    Some(if m == 0.0 { 16.0 } else { (-m.log10()).clamp(0.0, 16.0) })
}

pub fn measure(calc: &Calc, opts: &Opts, cases: Option<Vec<Vec<X>>>) -> Measured {
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    let recorded = cases.is_some();
    let made = cases.map_or_else(
        || {
            (0..opts.samples)
                .map(|_| {
                    calc.params
                        .iter()
                        .zip(&calc.shapes)
                        .map(|(n, s)| sample(n, s, opts, &mut r))
                        .collect()
                })
                .collect()
        },
        Ok,
    );
    let mut m = Measured { stats: HashMap::new(), summary: vec![], worst: None };
    let cases: Vec<Vec<X>> = match made {
        Ok(c) => c,
        Err(e) => {
            m.summary.push(format!("not measured: {e}"));
            return m;
        }
    };
    let (mut all, mut nan, mut lost, mut failed, mut why) = (vec![], 0, 0, 0, String::new());
    let mut low: Option<(f64, usize, Vec<X>)> = None;
    let mut long = 0;
    WORK_LEFT.set(WORK);
    for (i, c) in cases.iter().enumerate() {
        match run(calc, c) {
            Ok(r) if is_nan(&r.out) => {
                nan += 1;
                let mut known = false;
                r.out
                    .iter()
                    .for_each(|x| floats(x, &mut |_, x| known |= !x.is_nan() && !x.is_inf()));
                if known {
                    lost += 1;
                    for (k, s) in &r.stats {
                        m.stats.entry(*k).or_insert(Stat::FINE).range += s.range
                    }
                }
            }
            Ok(r) => {
                let d = worst(&r.out);
                all.push(d);
                for (k, s) in &r.stats {
                    let t = m.stats.entry(*k).or_insert(Stat::FINE);
                    t.worse(s);
                    t.flips += s.flips;
                    // Only worth a line where the result suffers from it.
                    t.range += if d < 1.0 { s.range } else { 0 };
                }
                if low.as_ref().is_none_or(|l| d < l.0) {
                    low = Some((d, i, r.out))
                }
            }
            Err(e) if e == TOO_LONG => long += 1,
            Err(e) => {
                failed += 1;
                why = e
            }
        }
    }
    let kind = if recorded { "recorded" } else { "sampled" };
    if let Some((d, i, out)) = low {
        m.worst = Some((d, cap(first_float(&out))));
        all.sort_by(f64::total_cmp);
        m.summary.push(format!(
            "measured on {} {kind} inputs: correct digits at worst {d:.1}, typically {:.1}",
            all.len(),
            all[all.len() / 2]
        ));
        if d < cap(first_float(&out)) - 1.0 {
            let at: Vec<String> = calc
                .params
                .iter()
                .zip(&cases[i])
                .map(|(n, x)| format!("{n} = {}", show(x)))
                .collect();
            m.summary.push(format!("  worst at {}", at.join(", ")));
            if let Some(c) = conditioning(calc, &cases[i], &out) {
                m.summary.push(format!("  there, rounding the inputs alone would leave {c:.1}"));
            }
        }
    }
    if lost > 0 {
        m.summary.push(format!("  {lost} inputs gave NaN although the exact result is a number"));
    }
    nan -= lost;
    if nan > 0 {
        m.summary.push(format!("  {nan} inputs gave NaN and are left out"));
    }
    if long > 0 {
        m.summary
            .push(format!("  {long} inputs take too many rounds and are left out; set --range"));
    }
    if failed > 0 {
        m.summary.push(format!("  {failed} inputs could not be evaluated ({why}); set --range"));
    }
    m
}
fn first_float(out: &[X]) -> Lit {
    let mut l = None;
    out.iter().for_each(|x| floats(x, &mut |f, _| l = l.or(Some(f))));
    l.unwrap_or(Lit::F64(0.0))
}

/// The operations that lose digits, worst first, and the decisions that rounding changes.
pub fn blame(calc: &Calc, m: &Measured, name: &mut dyn FnMut(&V) -> String) -> Vec<String> {
    let mut nodes: Vec<(V, String)> = vec![];
    let (mut todo, mut seen) =
        (vec![(calc.result.clone(), String::new())], std::collections::HashSet::new());
    todo.extend(calc.outs.iter().map(|o| (o.1.clone(), String::new())));
    while let Some((v, at)) = todo.pop() {
        if !seen.insert(Rc::as_ptr(&v)) {
            continue;
        }
        let at = if let E::Let(b) = &*v { b.at.clone() } else { at };
        if let E::LoopVar(l, i, ..) = &*v {
            let r = &calc.loops[*l];
            todo.extend([
                (r.vars[*i].0.clone(), at.clone()),
                (r.vars[*i].1.clone(), r.at.clone()),
                (r.cond.clone(), r.at.clone()),
            ]);
        }
        todo.extend(kids(&v).into_iter().map(|k| (k, at.clone())));
        nodes.push((v, at));
    }
    let get = |v: &V| m.stats.get(&Rc::as_ptr(v)).copied().unwrap_or(Stat::FINE);
    let place = |at: &str| if at.is_empty() { String::new() } else { format!("  [{at}]") };
    let mut lost: Vec<(f64, String)> = vec![];
    let harmless = m.worst.is_some_and(|(d, cap)| d >= cap - 1.0);
    for (v, at) in &nodes {
        let s = get(v);
        if s.drop >= NOTABLE {
            lost.push((
                s.drop,
                format!("loses up to {:.1} digits: `{}`{}", s.drop, name(v), place(at)),
            ))
        }
    }
    lost.sort_by(|a, b| b.0.total_cmp(&a.0));
    if harmless && !lost.is_empty() {
        let n = lost.len();
        lost = vec![(
            0.0,
            format!("{n} operations lose {NOTABLE} digits or more, but the result does not"),
        )];
    }
    let more = lost.len().saturating_sub(5);
    let mut out: Vec<String> = lost.into_iter().take(5).map(|x| x.1).collect();
    if more > 0 {
        out.push(format!("and {more} more operations that lose {NOTABLE} digits or more"))
    }
    for (v, at) in &nodes {
        let s = get(v);
        if s.range > 0 {
            out.push(format!("out of range on {} inputs: `{}`{}", s.range, name(v), place(at)))
        }
        if s.flips > 0 {
            out.push(format!(
                "exact arithmetic would decide otherwise on {} inputs: `{}`{}",
                s.flips,
                name(v),
                place(at)
            ))
        }
    }
    out
}

/// Recorded inputs, without their results.
pub fn inputs(cases: &[crate::eval::Case]) -> Vec<Vec<X>> {
    cases.iter().map(|c| c.args.iter().map(|a| parse(a)).collect()).collect()
}
