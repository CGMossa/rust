//! Evaluates the expression graph on recorded inputs, to prove that what the lens prints is what the program computes.
use std::collections::HashMap;
use std::rc::Rc;

use E::*;
use rug::Float;

use crate::error::{self, Shadow};
use crate::expr::*;
use crate::walk::Calc;

/// A value. Floats carry their exact counterpart when error is measured.
#[derive(Clone, Debug)]
pub enum X {
    N(Lit),
    S(Lit, Rc<Float>),
    Arr(Rc<Vec<X>>),
    Agg(i128, Rc<Vec<X>>),
}
impl X {
    fn plain(&self) -> X {
        if let X::S(l, _) = self { X::N(*l) } else { self.clone() }
    }
}
type R = Result<X, String>;
pub struct Case {
    pub args: Vec<String>,
    want: Vec<String>,
}

pub fn read_cases(file: &str) -> HashMap<String, Vec<Case>> {
    let mut m: HashMap<String, Vec<Case>> = HashMap::new();
    for l in std::fs::read_to_string(file).unwrap().lines() {
        let mut f: Vec<String> = l.split('\t').map(String::from).collect();
        let eq = f.iter().position(|x| x == "=>").expect("a case needs `=>`");
        let want = f.split_off(eq + 1);
        f.pop();
        let name = f.remove(0);
        m.entry(name).or_default().push(Case { args: f, want });
    }
    m
}
pub fn parse(s: &str) -> X {
    if let Some(s) = s.strip_prefix('[') {
        let (mut v, mut depth, mut cur) = (vec![], 0, String::new());
        for c in s[..s.len() - 1].chars() {
            match c {
                '[' => depth += 1,
                ']' => depth -= 1,
                _ => {}
            }
            if c == ',' && depth == 0 {
                v.push(parse(&cur));
                cur.clear()
            } else {
                cur.push(c)
            }
        }
        if !cur.is_empty() {
            v.push(parse(&cur))
        }
        return X::Arr(Rc::new(v));
    }
    X::N(match s.as_bytes()[0] {
        b'd' => Lit::F64(f64::from_bits(u64::from_str_radix(&s[1..], 16).unwrap())),
        b's' => Lit::F32(f32::from_bits(u32::from_str_radix(&s[1..], 16).unwrap())),
        _ => Lit::Int(s.parse().unwrap()),
    })
}
fn show(x: &X) -> String {
    match x {
        X::S(l, _) => show(&X::N(*l)),
        X::N(Lit::F64(f)) => format!("d{:x}", f.to_bits()),
        X::N(Lit::F32(f)) => format!("s{:x}", f.to_bits()),
        X::N(Lit::Int(i)) => i.to_string(),
        X::N(Lit::Bool(b)) => b.to_string(),
        X::Arr(v) => format!("[{}]", v.iter().map(show).collect::<Vec<_>>().join(",")),
        X::Agg(_, v) => format!("({})", v.iter().map(show).collect::<Vec<_>>().join(",")),
    }
}

pub fn check(name: &str, calc: &Calc, cases: &[Case]) {
    let (mut good, mut first) = (0, None);
    for c in cases {
        let mut m = Machine::new(calc, c.args.iter().map(|a| parse(a)).collect(), None);
        let got: Result<Vec<String>, String> = std::iter::once(&calc.result)
            .chain(calc.outs.iter().map(|(_, v)| v))
            .map(|v| m.eval(v).map(|x| show(&x)))
            .collect();
        let broken = calc.checks.iter().find(|k| {
            // Inside a loop there is no single value to look at.
            let once = !k.under.iter().chain([&k.needs]).any(|v| mentions(v, 0));
            once && k.under.iter().all(|v| matches!(m.truth(v), Ok(true)))
                && matches!(m.truth(&k.needs), Ok(false))
        });
        match got {
            Ok(g) if g == c.want && broken.is_none() => good += 1,
            Ok(g) if g == c.want => {
                let at = &broken.unwrap().at;
                first.get_or_insert(format!(
                    "  args {:?} pass a check that the lens says they fail: {at}",
                    c.args
                ));
            }
            g => {
                first.get_or_insert_with(|| {
                    format!(
                        "  first difference: args {:?}\n    want {:?}\n    got  {:?}",
                        c.args, c.want, g
                    )
                });
            }
        }
    }
    println!("{name}: {good}/{} bit-identical", cases.len());
    if let Some(f) = first {
        println!("{f}")
    }
}

pub struct Machine<'a> {
    calc: &'a Calc,
    env: HashMap<String, X>,
    /// One layer per loop that is running.
    memo: Vec<HashMap<*const E, X>>,
    loops: HashMap<usize, Vec<X>>,
    steps: usize,
    pub shadow: Option<Shadow>,
}
impl<'a> Machine<'a> {
    pub fn new(calc: &'a Calc, args: Vec<X>, shadow: Option<Shadow>) -> Self {
        let env = calc.params.iter().cloned().zip(args).collect();
        Machine { calc, env, memo: vec![HashMap::new()], loops: HashMap::new(), steps: 0, shadow }
    }
}
impl Machine<'_> {
    /// The result of `op` on `args`, with its exact counterpart if one is wanted.
    fn follow(&mut self, v: &V, op: &str, args: &[X], f: impl FnOnce(Vec<X>) -> R) -> R {
        let plain = f(args.iter().map(X::plain).collect())?;
        match &mut self.shadow {
            Some(s) => s.follow(v, op, args, plain),
            None => Ok(plain),
        }
    }
    pub fn eval(&mut self, v: &V) -> R {
        if let Some(x) = self.memo.iter().rev().find_map(|m| m.get(&Rc::as_ptr(v))) {
            return Ok(x.clone());
        }
        let x = self.compute(v)?;
        if let (Some(s), X::S(l, e)) = (&mut self.shadow, &x) {
            s.seen(v, *l, e)
        }
        self.memo.last_mut().unwrap().insert(Rc::as_ptr(v), x.clone());
        Ok(x)
    }
    fn truth(&mut self, v: &V) -> Result<bool, String> {
        match self.eval(v)? {
            X::N(Lit::Bool(b)) => Ok(b),
            X::N(Lit::Int(i)) => Ok(i != 0),
            x => Err(format!("not a condition: {x:?}")),
        }
    }
    fn nat(&mut self, v: &V) -> Result<usize, String> {
        match self.eval(v)? {
            X::N(Lit::Int(i)) if i >= 0 => Ok(i as usize),
            x => Err(format!("not an index: {x:?}")),
        }
    }
    fn compute(&mut self, v: &V) -> R {
        Ok(match &**v {
            Sym(s) => self.env.get(s).cloned().ok_or_else(|| format!("no value for {s}"))?,
            E::Num(n) => match self.shadow.as_mut().and_then(|s| s.exact.constant(*n)) {
                Some(x) => X::S(*n, Rc::new(x)),
                None => X::N(*n),
            },
            Bin("&&", a, b) => X::N(Lit::Bool(self.truth(a)? && self.truth(b)?)),
            Bin("||", a, b) => X::N(Lit::Bool(self.truth(a)? || self.truth(b)?)),
            Bin(o, a, b) => {
                let args = [self.eval(a)?, self.eval(b)?];
                self.follow(v, o, &args, |mut x| {
                    let b = x.pop().unwrap();
                    arith(o, x.pop().unwrap(), b)
                })?
            }
            Neg(a) => {
                let args = [self.eval(a)?];
                self.follow(v, "neg", &args, |x| {
                    Ok(X::N(match x[0] {
                        X::N(Lit::F64(x)) => Lit::F64(-x),
                        X::N(Lit::F32(x)) => Lit::F32(-x),
                        X::N(Lit::Int(x)) => Lit::Int(-x),
                        _ => return Err(format!("-{x:?}")),
                    }))
                })?
            }
            Not(a) => X::N(Lit::Bool(!self.truth(a)?)),
            Cast(t, a) => {
                let args = [self.eval(a)?];
                let op =
                    if matches!(t, Scalar::Int { .. }) { "float_to_int_unchecked" } else { "as" };
                self.follow(v, op, &args, |x| match x[0] {
                    X::N(n) => Ok(X::N(cast(t, n)?)),
                    _ => Err("cast of an aggregate".into()),
                })?
            }
            Bits(t, a) => match (t, self.eval(a)?.plain()) {
                (Scalar::F64, X::N(Lit::Int(i))) => X::N(Lit::F64(f64::from_bits(i as u64))),
                (Scalar::Int { .. }, X::N(Lit::F64(f))) => X::N(Lit::Int(f.to_bits() as i128)),
                (Scalar::F32, X::N(Lit::Int(i))) => X::N(Lit::F32(f32::from_bits(i as u32))),
                (Scalar::Int { .. }, X::N(Lit::F32(f))) => X::N(Lit::Int(f.to_bits() as i128)),
                (Scalar::Int { .. }, x @ X::N(Lit::Int(_))) => x,
                x => return Err(format!("bits {x:?}")),
            },
            Agg(n, _, d, f) => {
                let f = Rc::new(
                    f.iter()
                        .map(|x| {
                            if matches!(**x, Opaque(_)) {
                                Ok(X::Agg(0, Rc::new(vec![])))
                            } else {
                                self.eval(x)
                            }
                        })
                        .collect::<Result<Vec<_>, _>>()?,
                );
                if n == "[]" { X::Arr(f) } else { X::Agg(*d, f) }
            }
            AddrOf(a) | Deref(a) | Down(a, _) => self.eval(a)?,
            Elem(..) | Ptr(_) => return Err("a pointer used as a value".into()),
            Field(a, i, _) => match self.eval(a)? {
                X::Agg(_, f) if *i < f.len() => f[*i].clone(),
                x => return Err(format!("field {i} of {x:?}")),
            },
            Index(a, i) => {
                let i = self.nat(i)?;
                match self.eval(a)? {
                    X::Arr(f) if i < f.len() => f[i].clone(),
                    x => return Err(format!("[{i}] of {x:?}")),
                }
            }
            Store(a, i, x) => {
                let (i, x) = (self.nat(i)?, self.eval(x)?);
                let X::Arr(mut f) = self.eval(a)? else {
                    return Err("store into a non-array".into());
                };
                if i >= f.len() {
                    return Err(format!("store at {i}"));
                }
                Rc::make_mut(&mut f)[i] = x;
                X::Arr(f)
            }
            Len(a) => match self.eval(a)? {
                X::Arr(f) => X::N(Lit::Int(f.len() as i128)),
                x => return Err(format!("len of {x:?}")),
            },
            Discr(a, _) => match self.eval(a)? {
                X::Agg(d, _) => X::N(Lit::Int(d)),
                x => return Err(format!("variant of {x:?}")),
            },
            Call(n, x) => {
                let x = x.iter().map(|x| self.eval(x)).collect::<Result<Vec<_>, _>>()?;
                let op = n.trim_end_matches("num").trim_end_matches("imum");
                let op = match op {
                    "minimum" => "min",
                    "maximum" => "max",
                    o => o,
                };
                self.follow(v, op, &x, |x| call(op, &x))?
            }
            Ite(c, a, b) => {
                if self.truth(c)? {
                    self.eval(a)?
                } else {
                    self.eval(b)?
                }
            }
            Let(b) => self.eval(&b.val)?,
            LoopVar(l, i, ..) => {
                if !self.loops.contains_key(l) {
                    self.run(*l)?
                }
                self.loops[l][*i].clone()
            }
            Text(s) | Opaque(s) => return Err(format!("unknown value ⟨{s}⟩")),
            Never => return Err("impossible path".into()),
        })
    }
    /// Iterates one loop to its last iteration. Inner loops are forgotten whenever this one advances.
    fn run(&mut self, l: usize) -> Result<(), String> {
        let rec = &self.calc.loops[l];
        let mut vals = rec
            .vars
            .iter()
            .enumerate()
            .map(|(i, (init, _))| self.variable(l, i, init))
            .collect::<Result<Vec<_>, _>>()?;
        // Values computed outside stay known. What depends on this round is kept apart.
        let outer: Vec<usize> = self.loops.keys().copied().collect();
        self.memo.push(HashMap::new());
        let done = loop {
            self.steps += 1;
            let most = if self.shadow.is_some() { error::ROUNDS } else { 2_000_000 };
            if self.steps > most || !error::round() {
                break Err(error::TOO_LONG.into());
            }
            self.loops.retain(|k, _| outer.contains(k));
            self.memo.last_mut().unwrap().clear();
            self.loops.insert(l, vals);
            match self.truth(&rec.cond) {
                Ok(true) => {}
                Ok(false) => break Ok(()),
                Err(e) => break Err(e),
            }
            vals = rec
                .vars
                .iter()
                .enumerate()
                .map(|(i, (_, next))| self.variable(l, i, next))
                .collect::<Result<Vec<_>, _>>()?;
        };
        let last = self.memo.pop().unwrap();
        self.memo.last_mut().unwrap().extend(last);
        done
    }
    /// Loop state the result does not need may be a pointer or uninitialised.
    fn variable(&mut self, l: usize, i: usize, v: &V) -> R {
        if !self.calc.needed.contains(&(l, i)) {
            return Ok(X::Agg(-1, Rc::new(vec![])));
        }
        Ok(self.eval(v).unwrap_or(X::Agg(-1, Rc::new(vec![]))))
    }
}

fn arith(o: &str, a: X, b: X) -> R {
    macro_rules! float {
        ($x:ident, $y:ident, $k:ident) => {
            X::N(match o {
                "+" => Lit::$k($x + $y),
                "-" => Lit::$k($x - $y),
                "*" => Lit::$k($x * $y),
                "/" => Lit::$k($x / $y),
                "%" => Lit::$k($x % $y),
                "==" => Lit::Bool($x == $y),
                "!=" => Lit::Bool($x != $y),
                "<" => Lit::Bool($x < $y),
                "<=" => Lit::Bool($x <= $y),
                ">" => Lit::Bool($x > $y),
                ">=" => Lit::Bool($x >= $y),
                _ => return Err(format!("float {o}")),
            })
        };
    }
    Ok(match (a, b) {
        (X::N(Lit::F64(x)), X::N(Lit::F64(y))) => float!(x, y, F64),
        (X::N(Lit::F32(x)), X::N(Lit::F32(y))) => float!(x, y, F32),
        (X::N(Lit::Int(x)), X::N(Lit::Int(y))) => X::N(match o {
            "+" => Lit::Int(x + y),
            "-" => Lit::Int(x - y),
            "*" => Lit::Int(x * y),
            "/" if y != 0 => Lit::Int(x / y),
            "%" if y != 0 => Lit::Int(x % y),
            "&" => Lit::Int(x & y),
            "|" => Lit::Int(x | y),
            "^" => Lit::Int(x ^ y),
            "<<" => Lit::Int(x << y),
            ">>" => Lit::Int(x >> y),
            "==" => Lit::Bool(x == y),
            "!=" => Lit::Bool(x != y),
            "<" => Lit::Bool(x < y),
            "<=" => Lit::Bool(x <= y),
            ">" => Lit::Bool(x > y),
            ">=" => Lit::Bool(x >= y),
            _ => return Err(format!("int {o}")),
        }),
        (X::N(Lit::Bool(x)), X::N(Lit::Bool(y))) => X::N(Lit::Bool(match o {
            "&" => x & y,
            "|" => x | y,
            "^" | "!=" => x ^ y,
            "==" => x == y,
            _ => return Err(format!("bool {o}")),
        })),
        (a, b) => return Err(format!("{a:?} {o} {b:?}")),
    })
}
fn cast(t: &Scalar, n: Lit) -> Result<Lit, String> {
    let wrap = |i: i128, signed: bool, bits: u32| {
        if bits >= 128 {
            i
        } else {
            let m = i & ((1 << bits) - 1);
            if signed && m >> (bits - 1) == 1 { m - (1 << bits) } else { m }
        }
    };
    let clamp = |i: i128, signed: bool, bits: u32| {
        if signed {
            i.clamp(-(1 << (bits - 1)), (1 << (bits - 1)) - 1)
        } else {
            i.clamp(0, (1 << bits) - 1)
        }
    };
    Ok(match (t, n) {
        (Scalar::F64, Lit::Int(i)) => Lit::F64(i as f64),
        (Scalar::F32, Lit::Int(i)) => Lit::F32(i as f32),
        (Scalar::F64, Lit::F32(f)) => Lit::F64(f as f64),
        (Scalar::F32, Lit::F64(f)) => Lit::F32(f as f32),
        (Scalar::F64, Lit::F64(_)) | (Scalar::F32, Lit::F32(_)) => n,
        (Scalar::Int { signed, bits, .. }, Lit::Int(i)) => Lit::Int(wrap(i, *signed, *bits)),
        (Scalar::Int { .. }, Lit::Bool(b)) => Lit::Int(b as i128),
        (Scalar::Int { signed, bits, .. }, Lit::F64(f)) if *bits < 128 => {
            Lit::Int(clamp(f as i128, *signed, *bits))
        }
        (Scalar::Int { signed, bits, .. }, Lit::F32(f)) if *bits < 128 => {
            Lit::Int(clamp(f as i128, *signed, *bits))
        }
        (t, n) => return Err(format!("{n:?} as {t:?}")),
    })
}
fn call(n: &str, x: &[X]) -> R {
    macro_rules! fl {
        ($a:expr) => {
            Ok(match $a {
                "floor" => |x| x.floor(),
                "ceil" => |x| x.ceil(),
                "round" => |x| x.round(),
                "trunc" => |x| x.trunc(),
                "abs" => |x| x.abs(),
                "sqrt" => |x| x.sqrt(),
                "exp" => |x| x.exp(),
                "exp_m1" => |x| x.exp_m1(),
                "ln" => |x| x.ln(),
                "ln_1p" => |x| x.ln_1p(),
                "sin" => |x| x.sin(),
                "cos" => |x| x.cos(),
                "tan" => |x| x.tan(),
                "asin" => |x| x.asin(),
                "acos" => |x| x.acos(),
                "atan" => |x| x.atan(),
                "sinh" => |x| x.sinh(),
                "cosh" => |x| x.cosh(),
                "tanh" => |x| x.tanh(),
                "asinh" => |x| x.asinh(),
                "acosh" => |x| x.acosh(),
                "atanh" => |x| x.atanh(),
                "log2" => |x| x.log2(),
                "log10" => |x| x.log10(),
                "cbrt" => |x| x.cbrt(),
                n => return Err(format!("no evaluation rule for {n}")),
            })
        };
    }
    let some = |i: Option<i128>| {
        X::Agg(i.is_some() as i128, Rc::new(i.into_iter().map(|i| X::N(Lit::Int(i))).collect()))
    };
    match (n, x) {
        ("to_isize" | "to_i64", [X::N(Lit::F64(f))]) => {
            Ok(some((*f >= i64::MIN as f64 && *f < i64::MAX as f64).then_some(*f as i128)))
        }
        ("hypot", [X::N(Lit::F64(a)), X::N(Lit::F64(b))]) => Ok(X::N(Lit::F64(a.hypot(*b)))),
        ("copysign", [X::N(Lit::F64(a)), X::N(Lit::F64(b))]) => Ok(X::N(Lit::F64(a.copysign(*b)))),
        ("powf", [X::N(Lit::F64(a)), X::N(Lit::F64(b))]) => Ok(X::N(Lit::F64(a.powf(*b)))),
        ("powi", [X::N(Lit::F64(a)), X::N(Lit::Int(b))]) => Ok(X::N(Lit::F64(a.powi(*b as i32)))),
        ("hypot", [X::N(Lit::F32(a)), X::N(Lit::F32(b))]) => Ok(X::N(Lit::F32(a.hypot(*b)))),
        ("copysign", [X::N(Lit::F32(a)), X::N(Lit::F32(b))]) => Ok(X::N(Lit::F32(a.copysign(*b)))),
        ("powf", [X::N(Lit::F32(a)), X::N(Lit::F32(b))]) => Ok(X::N(Lit::F32(a.powf(*b)))),
        ("powi", [X::N(Lit::F32(a)), X::N(Lit::Int(b))]) => Ok(X::N(Lit::F32(a.powi(*b as i32)))),
        ("mul_add", [X::N(Lit::F32(a)), X::N(Lit::F32(b)), X::N(Lit::F32(c))]) => {
            Ok(X::N(Lit::F32(a.mul_add(*b, *c))))
        }
        ("mul_add", [X::N(Lit::F64(a)), X::N(Lit::F64(b)), X::N(Lit::F64(c))]) => {
            Ok(X::N(Lit::F64(a.mul_add(*b, *c))))
        }
        ("float_to_int_unchecked", [X::N(Lit::F64(f))]) => Ok(X::N(Lit::Int(*f as i128))),
        ("float_to_int_unchecked", [X::N(Lit::F32(f))]) => Ok(X::N(Lit::Int(*f as i128))),
        ("max", [X::N(Lit::F64(a)), X::N(Lit::F64(b))]) => Ok(X::N(Lit::F64(a.max(*b)))),
        ("min", [X::N(Lit::F64(a)), X::N(Lit::F64(b))]) => Ok(X::N(Lit::F64(a.min(*b)))),
        ("max", [X::N(Lit::F32(a)), X::N(Lit::F32(b))]) => Ok(X::N(Lit::F32(a.max(*b)))),
        ("min", [X::N(Lit::F32(a)), X::N(Lit::F32(b))]) => Ok(X::N(Lit::F32(a.min(*b)))),
        ("max", [X::N(Lit::Int(a)), X::N(Lit::Int(b))]) => Ok(X::N(Lit::Int(*a.max(b)))),
        ("min", [X::N(Lit::Int(a)), X::N(Lit::Int(b))]) => Ok(X::N(Lit::Int(*a.min(b)))),
        ("saturating_sub", [X::N(Lit::Int(a)), X::N(Lit::Int(b))]) => {
            Ok(X::N(Lit::Int((a - b).max(0))))
        }
        (n, [X::N(Lit::F64(a))]) => {
            let f: Result<fn(f64) -> f64, String> = fl!(n);
            Ok(X::N(Lit::F64(f?(*a))))
        }
        (n, [X::N(Lit::F32(a))]) => {
            let f: Result<fn(f32) -> f32, String> = fl!(n);
            Ok(X::N(Lit::F32(f?(*a))))
        }
        _ => Err(format!("no evaluation rule for {n}{x:?}")),
    }
}
