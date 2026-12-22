//! Measures rounding error: every float is computed a second time with hundreds of bits,
//! next to the ordinary value and along the same branches.
use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;

use rug::Float;
use rug::float::{Constant, Round};
use rug::ops::Pow;

use crate::Opts;
use crate::eval::{Machine, X, parse};
use crate::expr::*;
use crate::walk::Calc;

const START_BITS: u32 = 256;
/// Enough to add the largest and the smallest `f64` exactly.
const MAX_BITS: u32 = 4096;
/// Fewer digits lost than this is ordinary rounding.
const NOTABLE: f64 = 3.0;
/// How many inputs the search improves side by side.
const STARTS: usize = 4;

/// High-precision arithmetic (MPFR) that notices when its precision may not be enough.
pub struct Exact {
    p: u32,
    pub short: bool,
}
impl Exact {
    fn new(p: u32) -> Exact {
        Exact { p, short: false }
    }
    pub fn lit(&self, l: Lit) -> Option<Float> {
        Some(match l {
            Lit::F64(f) => Float::with_val(self.p, f),
            Lit::F32(f) => Float::with_val(self.p, f),
            Lit::Int(i) => Float::with_val(self.p, i),
            Lit::Bool(_) => return None,
        })
    }
    /// A constant of the source that is a rounded π, e, ln 2, ... means the real one.
    pub fn constant(&mut self, l: Lit) -> Option<Float> {
        use std::f64::consts as c;
        let (p, near) = (self.p, |x: f64| match l {
            Lit::F64(f) => f.abs() == x,
            Lit::F32(f) => f.abs() == x as f32,
            _ => false,
        });
        let int = |i: u32| Float::with_val(p, i);
        let pi = || Float::with_val(p, Constant::Pi);
        let mut found = None;
        for (x, over) in [
            (c::PI, 1),
            (c::FRAC_PI_2, 2),
            (c::FRAC_PI_3, 3),
            (c::FRAC_PI_4, 4),
            (c::FRAC_PI_6, 6),
            (c::FRAC_PI_8, 8),
            (c::PI / 180.0, 180),
        ] {
            if near(x) {
                found = Some(pi() / over)
            }
        }
        for (x, times) in [(c::FRAC_1_PI, 1), (c::FRAC_2_PI, 2), (180.0 / c::PI, 180)] {
            if near(x) {
                found = Some(int(times) / pi())
            }
        }
        if near(c::TAU) {
            found = Some(pi() * 2)
        }
        if near(c::E) {
            found = Some(int(1).exp())
        }
        if near(c::LN_2) {
            found = Some(int(2).ln())
        }
        if near(c::LN_10) {
            found = Some(int(10).ln())
        }
        if near(c::SQRT_2) {
            found = Some(int(2).sqrt())
        }
        if near(c::FRAC_1_SQRT_2) {
            found = Some(int(2).recip_sqrt())
        }
        let negative = matches!(l, Lit::F64(f) if f < 0.0) || matches!(l, Lit::F32(f) if f < 0.0);
        found.map(|x| if negative { -x } else { x })
    }
    fn add(&mut self, a: &Float, b: &Float) -> Float {
        let r = Float::with_val(self.p, a + b);
        // `None` for zero, infinity and NaN.
        let (Some(x), Some(y)) = (a.get_exp(), b.get_exp()) else { return r };
        let room = self.p as i64 - 64;
        // The smaller operand is partly rounded away.
        if (x as i64 - y as i64).abs() > room {
            self.short = true
        }
        // Nearly everything cancelled: what is left may be rounding error of this arithmetic.
        if r.get_exp().is_some_and(|e| x.max(y) as i64 - e as i64 > room) {
            if self.p < MAX_BITS { self.short = true } else { return Float::new(self.p) }
        }
        r
    }
    /// `None`: no rule for this operation.
    pub fn apply(&mut self, op: &str, x: &[Float]) -> Option<Float> {
        let p = self.p;
        // The result, and whether it was rounded.
        macro_rules! f {
            ($e:expr) => {
                Float::with_val_round(p, $e, Round::Nearest)
            };
        }
        let (r, rounded) = match (op, x) {
            ("+", [a, b]) => return Some(self.add(a, b)),
            ("-", [a, b]) => return Some(self.add(a, &Float::with_val(p, -b))),
            ("mul_add", [a, b, c]) => {
                let m = Float::with_val(p, a * b);
                return Some(self.add(&m, c));
            }
            ("as", [a]) => return Some(a.clone()),
            ("*", [a, b]) => f!(a * b),
            ("/", [a, b]) => f!(a / b),
            ("%", [a, b]) => f!(a % b),
            ("neg", [a]) => f!(-a),
            ("abs", [a]) => f!(a.abs_ref()),
            ("copysign", [a, b]) => f!(a.copysign_ref(b)),
            ("sqrt", [a]) => f!(a.sqrt_ref()),
            ("cbrt", [a]) => f!(a.cbrt_ref()),
            ("hypot", [a, b]) => f!(a.hypot_ref(b)),
            ("exp", [a]) => f!(a.exp_ref()),
            ("exp_m1", [a]) => f!(a.exp_m1_ref()),
            ("ln", [a]) => f!(a.ln_ref()),
            ("ln_1p", [a]) => f!(a.ln_1p_ref()),
            ("log2", [a]) => f!(a.log2_ref()),
            ("log10", [a]) => f!(a.log10_ref()),
            ("sin", [a]) => f!(a.sin_ref()),
            ("cos", [a]) => f!(a.cos_ref()),
            ("tan", [a]) => f!(a.tan_ref()),
            ("asin", [a]) => f!(a.asin_ref()),
            ("acos", [a]) => f!(a.acos_ref()),
            ("atan", [a]) => f!(a.atan_ref()),
            ("sinh", [a]) => f!(a.sinh_ref()),
            ("cosh", [a]) => f!(a.cosh_ref()),
            ("tanh", [a]) => f!(a.tanh_ref()),
            ("asinh", [a]) => f!(a.asinh_ref()),
            ("acosh", [a]) => f!(a.acosh_ref()),
            ("atanh", [a]) => f!(a.atanh_ref()),
            ("powf" | "powi", [a, b]) => f!(a.pow(b)),
            _ => return None,
        };
        // `tanh(100)` is not 1, but rounds to it: the difference needs more bits. Once is enough for
        // nearly all of `f64`, and `exp(ln(2))` would ask forever. So would `x * (1 / x)`; there the
        // arguments are rounded already, and more bits only help the functions.
        let function = !matches!(op, "*" | "/" | "%" | "sqrt" | "cbrt");
        let more = function && self.p == START_BITS && rounded != Ordering::Equal;
        if more && r.is_normal() && is_short(&r) {
            self.short = true
        }
        Some(r)
    }
}
/// Whether the last 64 bits of `x` are zeros.
fn is_short(x: &Float) -> bool {
    Float::with_val_round(x.prec() - 64, x, Round::Nearest).1 == Ordering::Equal
}

/// log2 of |x|, for finite nonzero `x`.
fn log2(x: &Float) -> f64 {
    let (m, e) = x.to_f64_exp();
    e as f64 + m.abs().log2()
}
fn cap(l: Lit) -> f64 {
    if matches!(l, Lit::F32(_)) { 7.2 } else { 16.0 }
}
/// Correct decimal digits of `got`, at most as many as the type can hold.
/// Whether the true value does not fit the format and `got` is what the format has for it:
/// an infinity, or zero or a subnormal next to it. That is the right answer, not a loss.
fn out_of_range(got: Lit, exact: &Float) -> bool {
    let (g, infinite, max, min, step) = match got {
        Lit::F64(f) => (Float::with_val(MAX_BITS, f), f.is_infinite(), 1024.0, -1022.0, -1074.0),
        Lit::F32(f) => (Float::with_val(MAX_BITS, f), f.is_infinite(), 128.0, -126.0, -149.0),
        _ => return false,
    };
    if g.is_nan() || exact.is_nan() || exact.is_zero() {
        return false;
    }
    if infinite || exact.is_infinite() {
        let large = exact.is_infinite() || log2(exact) >= max;
        return infinite && large && g.is_sign_negative() == exact.is_sign_negative();
    }
    let err = Float::with_val(MAX_BITS, &g - exact);
    log2(exact) < min && (err.is_zero() || log2(&err) <= step)
}
pub fn digits(got: Lit, exact: &Float) -> f64 {
    let g = match got {
        Lit::F64(f) => Float::with_val(MAX_BITS, f),
        Lit::F32(f) => Float::with_val(MAX_BITS, f),
        _ => return 16.0,
    };
    if g.is_nan() || exact.is_nan() {
        return if g.is_nan() && exact.is_nan() { cap(got) } else { 0.0 };
    }
    if g == *exact || out_of_range(got, exact) {
        return cap(got);
    }
    if g.is_infinite() || exact.is_infinite() || exact.is_zero() {
        return 0.0;
    }
    let err = Float::with_val(MAX_BITS, &g - exact);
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
fn cost(op: &str, p: u32) -> usize {
    let one = match op {
        "+" | "-" | "*" | "neg" | "abs" | "mul_add" => 1,
        "/" | "sqrt" => 4,
        _ => 150,
    };
    one * (p / START_BITS) as usize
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
    pub fn seen(&mut self, v: &V, l: Lit, x: &Float) {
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
                let c = big[0].partial_cmp(&big[1]);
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
                let x = big.swap_remove(0);
                let e = match op {
                    "floor" => x.floor(),
                    "ceil" => x.ceil(),
                    // Halfway cases go away from zero.
                    "round" => x.round(),
                    _ => x.trunc(),
                };
                if self.exact.lit(l).is_some_and(|l| l != e) {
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
fn floats(x: &X, f: &mut dyn FnMut(Lit, &Float)) {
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
    /// A relative step of either sign, from 1e-15 to 0.1.
    fn tiny(&mut self) -> f64 {
        10f64.powf(-1.0 - 14.0 * self.unit()).copysign(self.unit() - 0.5)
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
/// Where the floats are in `args`: the path to each, and the range its values may have.
type Slot = (Vec<usize>, Option<(f64, f64)>);
fn slots(calc: &Calc, args: &[X], opts: &Opts) -> Vec<Slot> {
    fn walk(name: &str, s: &Shape, x: &X, opts: &Opts, at: &mut Vec<usize>, out: &mut Vec<Slot>) {
        match (s, x) {
            (Shape::F64 | Shape::F32, _) => {
                let range = opts.ranges.iter().find(|x| x.0 == name).map(|x| (x.1, x.2));
                out.push((at.clone(), range))
            }
            (Shape::Array(e, _), X::Arr(v)) => {
                for (i, x) in v.iter().enumerate() {
                    at.push(i);
                    walk(name, e, x, opts, at, out);
                    at.pop();
                }
            }
            (Shape::Struct(f), X::Agg(_, v)) => {
                for (i, ((n, s), x)) in f.iter().zip(v.iter()).enumerate() {
                    at.push(i);
                    walk(&format!("{name}.{n}"), s, x, opts, at, out);
                    at.pop();
                }
            }
            _ => {}
        }
    }
    let mut out = vec![];
    for (i, ((n, s), x)) in calc.params.iter().zip(&calc.shapes).zip(args).enumerate() {
        walk(n, s, x, opts, &mut vec![i], &mut out)
    }
    out
}
/// `args` with the float at `path` replaced by what `f` makes of it.
fn changed(args: &[X], path: &[usize], f: &dyn Fn(Lit) -> Lit) -> Vec<X> {
    fn walk(x: &mut X, path: &[usize], f: &dyn Fn(Lit) -> Lit) {
        match x {
            X::N(l) => *l = f(*l),
            X::Arr(v) | X::Agg(_, v) => walk(&mut Rc::make_mut(v)[path[0]], &path[1..], f),
            X::S(..) => {}
        }
    }
    let mut a = args.to_vec();
    walk(&mut a[path[0]], &path[1..], f);
    a
}
fn at(args: &[X], path: &[usize]) -> f64 {
    let mut x = &args[path[0]];
    for i in &path[1..] {
        let (X::Arr(v) | X::Agg(_, v)) = x else { return 0.0 };
        x = &v[*i]
    }
    match x {
        X::N(Lit::F64(f)) => *f,
        X::N(Lit::F32(f)) => *f as f64,
        _ => 0.0,
    }
}
/// `args` with the float in `slot` set to `x`, or to the nearest value its range allows.
fn set(args: &[X], (path, range): &Slot, x: f64) -> Vec<X> {
    // Without a range: the sizes that random inputs have, or zero.
    let x = match range {
        Some((lo, hi)) => x.clamp(*lo, *hi),
        None if x == 0.0 => x,
        None => x.abs().clamp(1e-8, 1e8).copysign(x),
    };
    changed(args, path, &|l| match l {
        Lit::F32(_) => Lit::F32(x as f32),
        _ => Lit::F64(x),
    })
}
/// Inputs where formulas often fail: zero, one, the ends of the ranges, and pairs that nearly agree.
fn special(args: &[X], slots: &[Slot], r: &mut Rng) -> Vec<Vec<X>> {
    let mut out = vec![];
    for (i, s) in slots.iter().enumerate().take(8) {
        let (lo, hi) = s.1.unwrap_or((1e-8, 1e8));
        for x in [lo, hi, 0.0, 1.0 + r.tiny()] {
            // Outside the range it would only repeat an end.
            if s.1.is_none() || (lo..=hi).contains(&x) {
                out.push(set(args, s, x))
            }
        }
        for t in slots.iter().take(8).skip(i + 1) {
            out.push(set(args, t, at(args, &s.0) * (1.0 + r.tiny())))
        }
    }
    out
}
/// `args` with one float changed: by orders of magnitude, a little, or to nearly another one.
fn step(args: &[X], slots: &[Slot], r: &mut Rng) -> Vec<X> {
    let pick = |r: &mut Rng| (r.unit() * slots.len() as f64) as usize;
    let s = &slots[pick(r)];
    let x = at(args, &s.0);
    let y = match r.unit() {
        u if u < 0.4 => x * 10f64.powf(6.0 * r.unit() - 3.0),
        u if u < 0.7 => x * (1.0 + r.tiny()),
        u if u < 0.8 => 1.0 + r.tiny(),
        u if u < 0.9 => -x,
        _ => at(args, &slots[pick(r)].0) * (1.0 + r.tiny()),
    };
    set(args, s, y)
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
    let mut all = vec![];
    paths(&X::Arr(Rc::new(args.to_vec())), &mut vec![], &mut all);
    let next = |l| match l {
        Lit::F64(f) => Lit::F64(f.next_up()),
        Lit::F32(f) => Lit::F32(f.next_up()),
        l => l,
    };
    all.iter().take(64).map(|p| changed(args, p, &next)).collect()
}
/// Digits that would remain if every step were exact but the inputs had been rounded once.
fn conditioning(calc: &Calc, args: &[X], base: &[X]) -> Option<f64> {
    let values = |out: &[X]| {
        let mut v = vec![];
        out.iter().for_each(|x| floats(x, &mut |_, x| v.push(x.clone())));
        v
    };
    let most = cap(first_float(base));
    let base = values(base);
    if base.iter().any(|b| b.is_zero()) {
        return None;
    }
    let mut moved = vec![0f64; base.len()];
    for a in neighbours(args) {
        for (i, x) in values(&run(calc, &a).ok()?.out).iter().enumerate().take(base.len()) {
            let d = Float::with_val(MAX_BITS, x - &base[i]);
            if !d.is_zero() && !d.is_nan() && !base[i].is_zero() && !d.is_infinite() {
                // A neighbour is a whole step away; rounding moves a value by at most half of one.
                moved[i] += 2f64.powf(log2(&d) - log2(&base[i])) / 2.0
            }
        }
    }
    let m = moved.into_iter().fold(0.0, f64::max);
    Some(if m == 0.0 { most } else { (-m.log10()).clamp(0.0, most) })
}

pub fn measure(calc: &Calc, opts: &Opts, cases: Option<Vec<Vec<X>>>) -> Measured {
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    let recorded = cases.is_some();
    let mut m = Measured { stats: HashMap::new(), summary: vec![], worst: None };
    // Inputs that avoid a closed call say nothing about the calculation inside it.
    let mut reached = Reached::default();
    reached.add(
        &calc.loops,
        calc.outs.iter().map(|(_, v)| v).chain([&calc.result]).cloned().collect(),
    );
    let hidden: Vec<&str> =
        calc.kept.iter().filter(|n| reached.calls.contains(*n)).map(String::as_str).collect();
    if let [first, ..] = hidden[..] {
        let all = hidden.join(", ");
        m.summary.push(format!(
            "not measured: the result depends on {all}, which is kept closed; try --fn {first}"
        ));
        return m;
    }
    let made = cases.map_or_else(
        || {
            let one = |r: &mut Rng| {
                let params = calc.params.iter().zip(&calc.shapes);
                params.map(|(n, s)| sample(n, s, opts, r)).collect::<Result<Vec<_>, _>>()
            };
            (0..opts.samples).map(|_| one(&mut r)).collect()
        },
        Ok,
    );
    let cases: Vec<Vec<X>> = match made {
        Ok(c) => c,
        Err(e) => {
            m.summary.push(format!("not measured: {e}"));
            return m;
        }
    };
    WORK_LEFT.set(WORK);
    let mut t = Tried::default();
    let results: Vec<Option<f64>> = cases.iter().map(|c| t.run(calc, c, &mut m, true)).collect();
    let mut random: Vec<f64> = results.iter().flatten().copied().collect();
    let mut searched = 0;
    if !recorded && !random.is_empty() {
        WORK_LEFT.set(WORK);
        searched = search(calc, opts, &cases, &results, &mut t, &mut m, &mut r);
    }
    WORK_LEFT.set(WORK);
    if let Some((d, args, out)) = &t.low {
        let most = cap(first_float(out));
        m.worst = Some((*d, most));
        random.sort_by(f64::total_cmp);
        let kind = if recorded { "recorded" } else { "random" };
        let more = if searched > 0 { format!(" and {searched} searched") } else { String::new() };
        m.summary.push(format!(
            "{} {kind}{more} inputs: fewest correct digits found {d:.1}, typically {:.1}",
            random.len(),
            random[random.len() / 2]
        ));
        if *d < most - 1.0 {
            m.summary.push(format!("  fewest at {}", place(calc, args)));
            if let Some(c) = conditioning(calc, args, out) {
                m.summary.push(format!("  there, rounding the inputs alone would leave {c:.1}"));
            }
        }
        if let Some(f) = t.fault.filter(|f| f.lost >= 2.0 && f.digits > *d + 0.05) {
            m.summary.push(format!("  the formula itself loses most at {}", place(calc, &f.args)));
            m.summary.push(format!(
                "  there {:.1} are correct, and rounding the inputs alone would leave {:.1}",
                f.digits,
                f.digits + f.lost
            ));
        }
    }
    if t.lost > 0 {
        let n = t.lost;
        m.summary.push(format!("  {n} inputs gave NaN although the exact result is a number"));
    }
    if t.nan > 0 {
        m.summary.push(format!("  {} inputs gave NaN and are left out", t.nan));
    }
    if t.long > 0 {
        let n = t.long;
        m.summary.push(format!("  {n} inputs take too many rounds and are left out; set --range"));
    }
    if t.failed > 0 {
        let (n, why) = (t.failed, t.why);
        m.summary.push(format!("  {n} inputs could not be evaluated ({why}); set --range"));
    }
    m
}
fn place(calc: &Calc, args: &[X]) -> String {
    let all: Vec<String> =
        calc.params.iter().zip(args).map(|(n, x)| format!("{n} = {}", show(x))).collect();
    all.join(", ")
}
/// An input where the result is worse than rounding the inputs explains.
#[derive(Clone)]
struct Fault {
    lost: f64,
    digits: f64,
    args: Vec<X>,
}
#[derive(Default)]
struct Tried {
    /// fewest correct digits, with the input and the result
    low: Option<(f64, Vec<X>, Vec<X>)>,
    fault: Option<Fault>,
    out: Vec<X>,
    nan: usize,
    lost: usize,
    long: usize,
    failed: usize,
    why: String,
}
impl Tried {
    /// Correct digits of the result for `args`. What goes wrong is only counted for inputs that
    /// were not made up by the search, except for a NaN that should be a number.
    fn run(&mut self, calc: &Calc, args: &[X], m: &mut Measured, count: bool) -> Option<f64> {
        let r = match run(calc, args) {
            Ok(r) => r,
            Err(e) => {
                if count && e == TOO_LONG {
                    self.long += 1
                } else if count {
                    self.failed += 1;
                    self.why = e
                }
                return None;
            }
        };
        if is_nan(&r.out) {
            let mut known = false;
            r.out
                .iter()
                .for_each(|x| floats(x, &mut |_, x| known |= !x.is_nan() && !x.is_infinite()));
            if known {
                self.lost += 1;
                for (k, s) in &r.stats {
                    m.stats.entry(*k).or_insert(Stat::FINE).range += s.range
                }
            } else if count {
                self.nan += 1
            }
            return None;
        }
        let d = worst(&r.out);
        for (k, s) in &r.stats {
            let t = m.stats.entry(*k).or_insert(Stat::FINE);
            t.worse(s);
            t.flips += s.flips;
            // Only worth a line where the result suffers from it.
            t.range += if d < 1.0 { s.range } else { 0 };
        }
        if self.low.as_ref().is_none_or(|l| d < l.0) {
            self.low = Some((d, args.to_vec(), r.out.clone()))
        }
        self.out = r.out;
        Some(d)
    }
    /// Digits that the formula loses for `args`, where `digits` are correct, beyond what rounding
    /// the inputs explains. Skipped (`None`) if it cannot be more than `least`.
    fn blame(&mut self, calc: &Calc, args: &[X], digits: f64, least: f64) -> Option<Fault> {
        if cap(first_float(&self.out)) - digits <= least {
            return None;
        }
        let lost = conditioning(calc, args, &self.out)? - digits;
        let f = Fault { lost, digits, args: args.to_vec() };
        if self.fault.as_ref().is_none_or(|b| lost > b.lost) {
            self.fault = Some(f.clone())
        }
        (lost > least).then_some(f)
    }
}
/// Looks for inputs where the formula is at fault: first the usual suspects, then small and large
/// steps from the worst inputs known. Every formula loses digits next to a root, so the fewest
/// correct digits would be the wrong thing to look for.
fn search(
    calc: &Calc,
    opts: &Opts,
    cases: &[Vec<X>],
    results: &[Option<f64>],
    t: &mut Tried,
    m: &mut Measured,
    r: &mut Rng,
) -> usize {
    let mut known: Vec<(f64, &Vec<X>)> =
        results.iter().zip(cases).filter_map(|(d, c)| Some(((*d)?, c))).collect();
    known.sort_by(|a, b| a.0.total_cmp(&b.0));
    let Some((_, first)) = known.first() else { return 0 };
    if slots(calc, first, opts).is_empty() {
        return 0;
    }
    let mut tried = 0;
    let mut best: Vec<Fault> = vec![];
    let keep = |best: &mut Vec<Fault>, f: Option<Fault>| {
        best.extend(f);
        best.sort_by(|a, b| b.lost.total_cmp(&a.lost));
        best.truncate(STARTS);
    };
    // The worst inputs, and two ordinary ones: special values matter most where nothing else is odd.
    let mut from: Vec<Vec<X>> = known.iter().take(STARTS).map(|k| k.1.clone()).collect();
    from.extend(known.iter().rev().take(2).map(|k| k.1.clone()));
    for a in &from {
        // Again, because only the last result is kept. It was counted the first time.
        if let Ok(r) = run(calc, a) {
            let d = worst(&r.out);
            t.out = r.out;
            let f = t.blame(calc, a, d, f64::NEG_INFINITY);
            keep(&mut best, f.or(Some(Fault { lost: 0.0, digits: d, args: a.clone() })))
        }
    }
    let ordinary = known[known.len() - 1].1;
    for a in special(ordinary, &slots(calc, ordinary, opts), r) {
        if let Some(d) = t.run(calc, &a, m, false) {
            tried += 1;
            let f = t.blame(calc, &a, d, 0.5);
            keep(&mut best, f)
        }
    }
    for i in 0..opts.samples.max(100) {
        if best.is_empty() {
            break;
        }
        let k = i % best.len();
        let a = step(&best[k].args, &slots(calc, &best[k].args, opts), r);
        let Some(d) = t.run(calc, &a, m, false) else { continue };
        tried += 1;
        if let Some(f) = t.blame(calc, &a, d, best[k].lost) {
            best[k] = f
        }
    }
    tried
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
