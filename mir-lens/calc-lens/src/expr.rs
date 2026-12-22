//! The expression graph: values are shared nodes, so a subexpression used twice is one node.
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub type V = Rc<E>;

/// Steps of simplification allowed per function. Merged branches can make expressions explode;
/// when this runs out the lens says so instead of working for hours.
const WORK: usize = 10_000_000;
/// What opening a call costs, so that at most ten thousand are opened.
pub const CALL: usize = 1000;
thread_local! { static LEFT: Cell<usize> = const { Cell::new(WORK) } }
// The call being opened may use the steps above this.
thread_local! { static FLOOR: Cell<usize> = const { Cell::new(0) } }
// Names that a rewritten value has lost, by name and place: it was used, if not in this form.
thread_local! { static RENAMED: RefCell<HashSet<(String, String)>> = Default::default() }
/// A part of `v` is about to be taken out of a named choice, which drops the name.
pub fn opened(v: &V) {
    if let (Let(b), Ite(..)) = (&**v, &**peel(v)) {
        rename(b)
    }
}
pub fn forget_names() {
    RENAMED.with_borrow_mut(|r| r.clear())
}
pub fn renamed(b: &Bind) -> bool {
    RENAMED.with_borrow(|r| r.contains(&(b.name.clone(), b.at.clone())))
}
pub fn rename(b: &Bind) {
    RENAMED.with_borrow_mut(|r| r.insert((b.name.clone(), b.at.clone())));
}
pub fn refill() {
    LEFT.set(WORK);
    FLOOR.set(0)
}
/// Lets what follows use `n` steps, or fewer if less is allowed already. Gives the old floor.
pub fn allow(n: usize) -> usize {
    FLOOR.replace(FLOOR.get().max(LEFT.get().saturating_sub(n)))
}
/// Ends an `allow`. `back` steps are returned, for work that was thrown away.
pub fn restore(floor: usize, back: usize) {
    FLOOR.set(floor);
    LEFT.set(LEFT.get() + back)
}
pub fn spend() -> bool {
    let n = LEFT.get();
    LEFT.set(n.saturating_sub(1));
    n > FLOOR.get()
}
pub fn charge(n: usize) {
    LEFT.set(LEFT.get().saturating_sub(n))
}
pub fn left() -> usize {
    LEFT.get()
}
pub fn exhausted() -> bool {
    LEFT.get() <= FLOOR.get()
}

#[derive(Clone, Copy, Debug)]
pub enum Lit {
    F64(f64),
    F32(f32),
    Int(i128),
    Bool(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Scalar {
    F64,
    F32,
    Int { signed: bool, bits: u32, name: String },
    Other(String),
}

/// One step from a value to a part of it.
#[derive(Clone, Debug)]
pub enum Proj {
    Field(usize, String),
    Variant(usize),
    Index(V),
}

/// A place in tracked memory: a local of one call frame, and a path into it.
#[derive(Clone, Debug)]
pub struct Loc {
    pub key: (usize, usize),
    pub path: Vec<Proj>,
}

/// A named local of the source program.
#[derive(Debug)]
pub struct Bind {
    pub id: usize,
    pub name: String,
    pub at: String,
    pub val: V,
}

#[derive(Debug)]
pub enum E {
    Sym(String),
    Num(Lit),
    /// A constant the lens does not decode; shown, never folded.
    Text(String),
    Bin(&'static str, V, V),
    Neg(V),
    Not(V),
    Cast(Scalar, V),
    /// Reinterpretation of the bits, e.g. `f64::to_bits`.
    Bits(Scalar, V),
    /// name, variant index, discriminant, fields. Arrays are named `[]`.
    Agg(String, usize, i128, Vec<V>),
    Ptr(Loc),
    /// A pointer to an array, moved to one of its elements.
    Elem(V, V),
    AddrOf(V),
    Deref(V),
    Field(V, usize, String),
    Down(V, usize),
    Index(V, V),
    Store(V, V, V),
    Len(V),
    Discr(V, Rc<Vec<(i128, String)>>),
    Call(String, Vec<V>),
    Ite(V, V, V),
    Let(Rc<Bind>),
    /// loop, position in the loop's variables, name, value on entry, whether the loop runs at all
    LoopVar(usize, usize, String, V, Rc<OnceCell<V>>),
    Opaque(String),
    /// The value on a path that cannot happen.
    Never,
}
use E::*;

/// What kind of value an argument is.
#[derive(Clone, Debug)]
pub enum Shape {
    F64,
    F32,
    /// signed?
    Int(bool),
    Bool,
    /// element, length if fixed
    Array(Box<Shape>, Option<usize>),
    /// field names and shapes
    Struct(Vec<(String, Shape)>),
    Other(String),
}
impl Shape {
    pub fn has_float(&self) -> bool {
        match self {
            Shape::F64 | Shape::F32 => true,
            Shape::Array(e, _) => e.has_float(),
            Shape::Struct(f) => f.iter().any(|f| f.1.has_float()),
            _ => false,
        }
    }
}
/// Something that has to hold, or the program stops.
pub struct Check {
    pub needs: V,
    /// Only checked where all of these hold.
    pub under: Vec<V>,
    pub why: String,
    pub at: String,
    /// Several calls down in the standard library, where it guards that library's own workings.
    pub deep: bool,
}
impl Check {
    /// As `base + k < limit`, if it is of that form. Without a base: `k < limit`.
    pub fn bound(&self) -> Option<(Option<V>, i128, V)> {
        let (low, limit, less) = match &**peel(&self.needs) {
            Bin("<", a, b) => (a, b, 0),
            Bin(">=", a, b) => (b, a, 1),
            _ => return None,
        };
        if !is_int(low) && !is_int(limit) {
            return None;
        }
        Some(match &**peel(low) {
            Num(Lit::Int(k)) => (None, k - less, limit.clone()),
            Bin("+", a, k) if as_int(k).is_some() => {
                (Some(a.clone()), as_int(k)? - less, limit.clone())
            }
            _ => (Some(low.clone()), -less, limit.clone()),
        })
    }
}
pub struct LoopRec {
    pub at: String,
    pub names: Vec<String>,
    pub vars: Vec<(V, V)>,
    pub cond: V,
}

/// Everything that some values depend on.
#[derive(Default)]
pub struct Reached {
    pub seen: HashSet<*const E>,
    pub names: HashSet<(String, String)>,
    pub symbols: HashSet<String>,
    /// Calls that stayed calls.
    pub calls: HashSet<String>,
    /// Something the lens could not model, which may depend on anything.
    pub unknown: bool,
    /// Loop variables: loop, position.
    pub vars: HashSet<(usize, usize)>,
}
impl Reached {
    pub fn add(&mut self, loops: &[LoopRec], mut todo: Vec<V>) {
        while let Some(v) = todo.pop() {
            if !self.seen.insert(Rc::as_ptr(&v)) {
                continue;
            }
            match &*v {
                Opaque(_) => self.unknown = true,
                Sym(n) => {
                    self.symbols.insert(n.clone());
                }
                Let(b) => {
                    self.names.insert((b.name.clone(), b.at.clone()));
                }
                // What the call writes to is named `call.out0`.
                Call(n, _) => {
                    self.calls.insert(n.split(".out").next().unwrap().to_string());
                }
                LoopVar(l, i, ..) => {
                    self.vars.insert((*l, *i));
                    let r = &loops[*l];
                    todo.extend([&r.vars[*i].0, &r.vars[*i].1, &r.cond].map(V::clone))
                }
                Ptr(l) => todo.extend(l.path.iter().filter_map(|p| match p {
                    Proj::Index(i) => Some(i.clone()),
                    _ => None,
                })),
                _ => {}
            }
            todo.extend(kids(&v));
        }
    }
}
pub fn int(i: i128) -> V {
    Rc::new(Num(Lit::Int(i)))
}
pub fn boolean(b: bool) -> V {
    Rc::new(Num(Lit::Bool(b)))
}
pub fn opaque(s: impl Into<String>) -> V {
    Rc::new(Opaque(s.into()))
}
pub fn unit() -> V {
    Rc::new(Agg("()".into(), 0, 0, vec![]))
}

/// The value behind any source-level names.
pub fn peel(mut v: &V) -> &V {
    while let Let(b) = &**v {
        v = &b.val
    }
    v
}
/// The pointer inside newtypes such as `NonNull<T>`, or `v` itself.
pub fn bare(v: &V) -> &V {
    let mut p = peel(v);
    while let Agg(n, _, _, f) = &**p {
        if n == "[]" || f.len() != 1 {
            return peel(v);
        }
        p = peel(&f[0])
    }
    if matches!(&**p, Ptr(_) | Elem(..)) { p } else { peel(v) }
}
/// Pseudo-field: the position of an element pointer, so a loop can vary it alone.
pub const POSITION: usize = usize::MAX;
pub fn as_int(v: &V) -> Option<i128> {
    match &**peel(v) {
        Num(Lit::Int(i)) => Some(*i),
        Num(Lit::Bool(b)) => Some(*b as i128),
        _ => None,
    }
}
pub fn as_bool(v: &V) -> Option<bool> {
    if let Num(Lit::Bool(b)) = &**peel(v) { Some(*b) } else { None }
}

pub fn kids(v: &V) -> Vec<V> {
    match &**v {
        Bin(_, a, b) | Index(a, b) | Elem(a, b) => vec![a.clone(), b.clone()],
        Neg(a)
        | Not(a)
        | Cast(_, a)
        | Bits(_, a)
        | AddrOf(a)
        | Deref(a)
        | Field(a, ..)
        | Down(a, _)
        | Len(a)
        | Discr(a, _) => vec![a.clone()],
        Agg(_, _, _, x) | Call(_, x) => x.clone(),
        Store(a, b, c) | Ite(a, b, c) => vec![a.clone(), b.clone(), c.clone()],
        Let(b) => vec![b.val.clone()],
        _ => vec![],
    }
}

/// The array of which `v` is an element-by-element copy.
pub fn copied(v: &V) -> Option<V> {
    let Agg(n, _, _, f) = &**peel(v) else { return None };
    if n != "[]" {
        return None;
    }
    let from = |(i, x): (usize, &V)| match &**peel(&copied(x).unwrap_or_else(|| x.clone())) {
        Index(a, k) if as_int(k) == Some(i as i128) => Some(a.clone()),
        _ => None,
    };
    let mut all = f.iter().enumerate().map(from);
    let a = all.next()??;
    all.all(|b| b.is_some_and(|b| same(&a, &b))).then_some(a)
}
/// Certainly an integer. `false` means a float, or not known.
pub fn is_int(v: &V) -> bool {
    // One integer operand is enough. Shared parts are visited once.
    let (mut todo, mut seen) = (vec![v.clone()], std::collections::HashSet::new());
    while let Some(v) = todo.pop() {
        let v = peel(&v);
        if !seen.insert(Rc::as_ptr(v)) {
            continue;
        }
        match &**v {
            Num(Lit::Int(_)) | Len(_) | Discr(..) | Cast(Scalar::Int { .. }, _) => return true,
            Call(n, _) if n == "float_to_int_unchecked" => return true,
            Bin("+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" | "<<" | ">>", a, b)
            | Ite(_, a, b) => todo.extend([a.clone(), b.clone()]),
            Neg(a) | LoopVar(_, _, _, a, _) => todo.push(a.clone()),
            Call(n, x)
                if matches!(n.as_str(), "max" | "min" | "saturating_sub" | "saturating_add") =>
            {
                todo.extend(x.iter().cloned())
            }
            _ => {}
        }
    }
    false
}
/// Structural equality with a work limit; `false` only means "not proven equal".
pub fn same(a: &V, b: &V) -> bool {
    eq(a, b, &mut 2000)
}
fn eq(a: &V, b: &V, fuel: &mut usize) -> bool {
    let (a, b) = (peel(a), peel(b));
    if Rc::ptr_eq(a, b) {
        return true;
    }
    if *fuel == 0 || !spend() {
        return false;
    }
    *fuel -= 1;
    let head = match (&**a, &**b) {
        (Sym(x), Sym(y)) | (Text(x), Text(y)) => x == y,
        (Num(x), Num(y)) => match (x, y) {
            (Lit::F64(x), Lit::F64(y)) => x.to_bits() == y.to_bits(),
            (Lit::F32(x), Lit::F32(y)) => x.to_bits() == y.to_bits(),
            (Lit::Int(x), Lit::Int(y)) => x == y,
            (Lit::Bool(x), Lit::Bool(y)) => x == y,
            _ => false,
        },
        (Bin(x, ..), Bin(y, ..)) => x == y,
        (Cast(x, _), Cast(y, _)) | (Bits(x, _), Bits(y, _)) => x == y,
        (Agg(x, i, ..), Agg(y, j, ..)) => x == y && i == j,
        (Ptr(x), Ptr(y)) => {
            return x.key == y.key
                && x.path.len() == y.path.len()
                && x.path.iter().zip(&y.path).all(|p| match p {
                    (Proj::Field(i, _), Proj::Field(j, _))
                    | (Proj::Variant(i), Proj::Variant(j)) => i == j,
                    (Proj::Index(i), Proj::Index(j)) => eq(i, j, fuel),
                    _ => false,
                });
        }
        (Field(_, i, _), Field(_, j, _)) | (Down(_, i), Down(_, j)) => i == j,
        (Call(x, _), Call(y, _)) => x == y,
        (LoopVar(l, i, ..), LoopVar(m, j, ..)) => return l == m && i == j,
        (Never, Never) => true,
        (Opaque(_), _) => false,
        (x, y) => std::mem::discriminant(x) == std::mem::discriminant(y),
    };
    let (x, y) = (kids(a), kids(b));
    head && x.len() == y.len() && x.iter().zip(&y).all(|(p, q)| eq(p, q, fuel))
}

/// `v`, given that `fact` is known to be `truth`. Looks only through conditions.
pub fn assume(v: &V, fact: &V, truth: bool) -> V {
    match (&**peel(fact), truth) {
        (Not(f), _) => assume(v, f, !truth),
        (Bin("&&", a, b), true) | (Bin("||", a, b), false) => {
            assume(&assume(v, a, truth), b, truth)
        }
        _ => under(v, fact, truth, &mut HashMap::new()),
    }
}
/// Where a float must lie, given one comparison with a constant.
#[derive(Clone, Copy)]
struct Range {
    lo: f64,
    hi: f64,
    /// The bound itself is excluded.
    above: bool,
    below: bool,
    nan: bool,
}
fn float(v: &V) -> Option<f64> {
    match &**peel(v) {
        Num(Lit::F64(x)) => Some(*x),
        Num(Lit::F32(x)) => Some(*x as f64),
        _ => None,
    }
    .filter(|x| !x.is_nan())
}
fn flip(op: &str) -> &str {
    match op {
        "<" => ">",
        "<=" => ">=",
        ">" => "<",
        ">=" => "<=",
        o => o,
    }
}
/// `v` as `x op constant`.
fn against_constant(v: &V) -> Option<(&str, &V, f64)> {
    let Bin(op @ ("<" | "<=" | ">" | ">=" | "==" | "!="), a, b) = &**v else { return None };
    match (float(a), float(b)) {
        (None, Some(c)) => Some((op, a, c)),
        (Some(c), None) => Some((flip(op), b, c)),
        _ => None,
    }
}
/// Whether the comparison `v` is decided by knowing that `fact` is `truth`.
fn decided(v: &V, fact: &V, truth: bool) -> Option<bool> {
    let ((op, x, c), (known, y, k)) = (against_constant(v)?, against_constant(fact)?);
    let all =
        Range { lo: f64::NEG_INFINITY, hi: f64::INFINITY, above: false, below: false, nan: false };
    // A comparison that is false may be false because of a NaN.
    let r = match (known, truth) {
        ("<", true) => Range { hi: k, below: true, ..all },
        ("<=", true) => Range { hi: k, ..all },
        (">", true) => Range { lo: k, above: true, ..all },
        (">=", true) => Range { lo: k, ..all },
        ("==", true) | ("!=", false) => Range { lo: k, hi: k, ..all },
        ("<", false) => Range { lo: k, nan: true, ..all },
        ("<=", false) => Range { lo: k, above: true, nan: true, ..all },
        (">", false) => Range { hi: k, nan: true, ..all },
        (">=", false) => Range { hi: k, below: true, nan: true, ..all },
        _ => return None,
    };
    let r = range_of(x, y, r)?;
    let under = r.hi < c || r.hi == c && r.below;
    let over = r.lo > c || r.lo == c && r.above;
    match op {
        "<" if under && !r.nan => Some(true),
        "<" if r.lo >= c => Some(false),
        "<=" if r.hi <= c && !r.nan => Some(true),
        "<=" if over => Some(false),
        ">" if over && !r.nan => Some(true),
        ">" if r.hi <= c => Some(false),
        ">=" if r.lo >= c && !r.nan => Some(true),
        ">=" if under => Some(false),
        "==" if under || over => Some(false),
        "!=" if under || over => Some(true),
        _ => None,
    }
}
/// The range of `x`, where `y` lies in `r`: for `x` = `y`, `-y`, `c - y`, `y - c` or `y + c`.
fn range_of(x: &V, y: &V, r: Range) -> Option<Range> {
    if same(x, y) {
        return Some(r);
    }
    let negated =
        |r: Range| Range { lo: -r.hi, hi: -r.lo, above: r.below, below: r.above, nan: r.nan };
    // Rounding keeps the order of two values, but can make them equal. Only f64 is computed here.
    let shifted = |r: Range, c: f64| {
        c.is_finite().then(|| Range {
            lo: r.lo + c,
            hi: r.hi + c,
            above: false,
            below: false,
            nan: r.nan,
        })
    };
    let f64s = |v: &V| if let Num(Lit::F64(c)) = &**peel(v) { Some(*c) } else { None };
    match &**peel(x) {
        Neg(a) if same(a, y) => Some(negated(r)),
        Bin("-", a, b) if same(b, y) => shifted(negated(r), f64s(a)?),
        Bin("-", a, b) if same(a, y) => shifted(r, -f64s(b)?),
        Bin("+", a, b) if same(a, y) => shifted(r, f64s(b)?),
        Bin("+", a, b) if same(b, y) => shifted(r, f64s(a)?),
        _ => None,
    }
}
/// `memo`: a shared part is visited once, or the work doubles with every merged branch.
fn under(v: &V, fact: &V, truth: bool, memo: &mut HashMap<*const E, V>) -> V {
    if as_bool(v).is_some() || !matches!(**v, Bin(..) | Not(_) | Ite(..)) || !spend() {
        return v.clone();
    }
    if let Some(x) = memo.get(&Rc::as_ptr(v)) {
        return x.clone();
    }
    let x = match &**v {
        Bin("&&" | "||" | "==" | "!=" | "<" | "<=" | ">" | ">=", ..) if same(v, fact) => {
            boolean(truth)
        }
        Bin("==" | "!=", ..) if same(&not(v.clone()), fact) => boolean(!truth),
        Bin(..) if let Some(b) = decided(v, fact, truth) => boolean(b),
        Bin(o @ ("&&" | "||"), a, b) => {
            let (x, y) = (under(a, fact, truth, memo), under(b, fact, truth, memo));
            if Rc::ptr_eq(&x, a) && Rc::ptr_eq(&y, b) {
                v.clone()
            } else if *o == "&&" {
                and(x, y)
            } else {
                or(x, y)
            }
        }
        Not(a) => {
            let x = under(a, fact, truth, memo);
            if Rc::ptr_eq(&x, a) { v.clone() } else { not(x) }
        }
        Ite(c, a, b) => {
            let (d, x, y) = (
                under(c, fact, truth, memo),
                under(a, fact, truth, memo),
                under(b, fact, truth, memo),
            );
            if Rc::ptr_eq(&d, c) && Rc::ptr_eq(&x, a) && Rc::ptr_eq(&y, b) {
                v.clone()
            } else {
                choose(&d, x, y)
            }
        }
        _ => v.clone(),
    };
    memo.insert(Rc::as_ptr(v), x.clone());
    x
}
pub fn not(v: V) -> V {
    if let Some(b) = as_bool(&v) {
        return boolean(!b);
    }
    match &*v {
        Not(x) => x.clone(),
        // Only `==` and `!=` may be flipped: `!(a < b)` differs from `a >= b` on NaN.
        Bin("==", a, b) => Rc::new(Bin("!=", a.clone(), b.clone())),
        Bin("!=", a, b) => Rc::new(Bin("==", a.clone(), b.clone())),
        Bin("||", a, b) if matches!((&**a, &**b), (Not(_), Not(_))) => {
            and(not(a.clone()), not(b.clone()))
        }
        Bin("&&", a, b) if matches!((&**a, &**b), (Not(_), Not(_))) => {
            or(not(a.clone()), not(b.clone()))
        }
        _ => Rc::new(Not(v)),
    }
}
pub fn and(a: V, b: V) -> V {
    match (as_bool(&a), as_bool(&b)) {
        (Some(false), _) | (_, Some(true)) => a,
        (Some(true), _) | (_, Some(false)) => b,
        _ => Rc::new(Bin("&&", a, b)),
    }
}
pub fn or(a: V, b: V) -> V {
    match (as_bool(&a), as_bool(&b)) {
        (Some(true), _) | (_, Some(false)) => return a,
        (Some(false), _) | (_, Some(true)) => return b,
        _ => {}
    }
    if same(&a, &not(b.clone())) {
        return boolean(true);
    }
    if let (Bin("&&", p, q), Bin("&&", r, s)) = (&*a, &*b) {
        if same(p, r) {
            return and(p.clone(), or(q.clone(), s.clone()));
        }
    }
    // (p && q) || !p  ==  q || !p
    if let Bin("&&", p, q) = &*a {
        if same(p, &not(b.clone())) {
            return or(q.clone(), b);
        }
    }
    if let Bin("&&", p, q) = &*b {
        if same(p, &not(a.clone())) {
            return or(a, q.clone());
        }
    }
    Rc::new(Bin("||", a, b))
}
pub fn ite(c: &V, a: V, b: V) -> V {
    // A negated condition reads backwards.
    if let Not(d) = &**c {
        return ite(d, b, a);
    }
    let (a, b) = (assume(&a, c, true), assume(&b, c, false));
    choose(c, a, b)
}
fn choose(c: &V, a: V, b: V) -> V {
    match as_bool(c) {
        Some(true) => return a,
        Some(false) => return b,
        None => {}
    }
    if matches!(*a, Never) || same(&a, &b) {
        return b;
    }
    if matches!(*b, Never) {
        return a;
    }
    // A loop that does not run leaves its variables as they were.
    let idle = |v: &V, other: &V, runs: &V| matches!(&**peel(v), LoopVar(_, _, _, init, first) if same(init, other) && first.get().is_some_and(|f| same(f, runs)));
    if idle(&a, &b, c) {
        return a;
    }
    if idle(&b, &a, &not(c.clone())) {
        return b;
    }
    // Two positions in one array.
    if let (Elem(p, i), Elem(q, j)) = (&**bare(&a), &**bare(&b)) {
        if same(p, q) {
            return Rc::new(Elem(p.clone(), ite(c, i.clone(), j.clone())));
        }
    }
    if let (Agg(m, i, d, x), Agg(n, j, _, y)) = (&**peel(&a), &**peel(&b)) {
        if m == n && i == j && x.len() == y.len() {
            return Rc::new(Agg(
                m.clone(),
                *i,
                *d,
                x.iter().zip(y).map(|(p, q)| ite(c, p.clone(), q.clone())).collect(),
            ));
        }
    }
    match (as_bool(&a), as_bool(&b)) {
        (Some(true), Some(false)) => return c.clone(),
        (Some(false), Some(true)) => return not(c.clone()),
        (Some(false), None) => return and(not(c.clone()), b),
        (None, Some(false)) => return and(c.clone(), a),
        (Some(true), None) => return or(c.clone(), b),
        (None, Some(true)) => return or(not(c.clone()), a),
        _ => {}
    }
    Rc::new(Ite(c.clone(), a, b))
}

/// Whether `v` mentions a variable of loop `l` or of a loop inside it (those have higher numbers).
pub fn mentions(v: &V, l: usize) -> bool {
    let (mut todo, mut seen) = (vec![v.clone()], std::collections::HashSet::new());
    while let Some(v) = todo.pop() {
        if !spend() {
            return true;
        }
        if !seen.insert(Rc::as_ptr(&v)) {
            continue;
        }
        match &*v {
            LoopVar(m, ..) if *m >= l => return true,
            Ptr(p) => todo.extend(
                p.path
                    .iter()
                    .filter_map(|p| if let Proj::Index(i) = p { Some(i.clone()) } else { None }),
            ),
            _ => {}
        }
        todo.extend(kids(&v));
    }
    false
}
/// `v` with every part for which `f` gives a replacement replaced. Changed parts lose their source names.
pub fn rewrite(v: &V, f: &dyn Fn(&V) -> Option<V>, memo: &mut HashMap<*const E, V>) -> V {
    if !spend() {
        return v.clone();
    }
    if let Some(x) = memo.get(&Rc::as_ptr(v)) {
        return x.clone();
    }
    let old = kids(v);
    let x = f(v).unwrap_or_else(|| {
        let k: Vec<V> = old.iter().map(|k| rewrite(k, f, memo)).collect();
        if k.iter().zip(&old).all(|(a, b)| Rc::ptr_eq(a, b)) {
            return v.clone();
        }
        let k = |i: usize| k[i].clone();
        match &**v {
            Bin("&&", ..) => and(k(0), k(1)),
            Bin("||", ..) => or(k(0), k(1)),
            Bin(o, ..) => binary(o, k(0), k(1)),
            Neg(_) => Rc::new(Neg(k(0))),
            Not(_) => not(k(0)),
            Cast(t, _) => Rc::new(Cast(t.clone(), k(0))),
            Bits(t, _) => Rc::new(Bits(t.clone(), k(0))),
            Agg(n, i, d, x) => Rc::new(Agg(n.clone(), *i, *d, (0..x.len()).map(k).collect())),
            Call(n, x) => Rc::new(Call(n.clone(), (0..x.len()).map(k).collect())),
            Elem(..) => Rc::new(Elem(k(0), k(1))),
            AddrOf(_) => Rc::new(AddrOf(k(0))),
            Deref(_) => Rc::new(Deref(k(0))),
            Field(_, i, n) => project(&k(0), &Proj::Field(*i, n.clone())),
            Down(_, i) => project(&k(0), &Proj::Variant(*i)),
            Index(..) => index(&k(0), &k(1)),
            Store(..) => Rc::new(Store(k(0), k(1), k(2))),
            Len(_) => len(&k(0)),
            Discr(_, n) => Rc::new(Discr(k(0), n.clone())),
            Ite(..) => ite(&k(0), k(1), k(2)),
            Let(b) => {
                rename(b);
                k(0)
            }
            _ => unreachable!("only nodes with parts can change"),
        }
    });
    memo.insert(Rc::as_ptr(v), x.clone());
    x
}

pub fn project(v: &V, p: &Proj) -> V {
    if !spend() {
        return opaque("gave up");
    }
    opened(v);
    let q = peel(v);
    match (&**q, p) {
        (Never, _) => q.clone(),
        (_, Proj::Field(POSITION, _)) if let Elem(_, i) = &**bare(v) => i.clone(),
        // A pointer has no fields: this is a newtype around it, seen through another type.
        (Elem(..) | Ptr(_), Proj::Field(..)) => q.clone(),
        (Agg(_, _, _, f), Proj::Field(i, _)) if *i < f.len() => f[*i].clone(),
        (Agg(_, j, ..), Proj::Variant(i)) => {
            if i == j {
                q.clone()
            } else {
                Rc::new(Never)
            }
        }
        (Ite(c, a, b), Proj::Field(..) | Proj::Variant(_)) => ite(c, project(a, p), project(b, p)),
        (_, Proj::Field(i, n)) => Rc::new(Field(v.clone(), *i, n.clone())),
        (_, Proj::Variant(i)) => Rc::new(Down(v.clone(), *i)),
        (_, Proj::Index(i)) => index(v, i),
    }
}
fn index(v: &V, i: &V) -> V {
    match (&**peel(v), as_int(i)) {
        (Agg(n, _, _, f), Some(k)) if n == "[]" && (k as usize) < f.len() => f[k as usize].clone(),
        (Store(a, j, x), k) => {
            if same(i, j) {
                x.clone()
            } else if k.is_some() && as_int(j).is_some() {
                index(a, i)
            } else {
                Rc::new(Index(v.clone(), i.clone()))
            }
        }
        (Call(n, x), _) if n == "repeat" => x[0].clone(),
        _ => Rc::new(Index(v.clone(), i.clone())),
    }
}
/// `v` with the part at `path` replaced.
pub fn replace(v: Option<&V>, path: &[Proj], new: V) -> V {
    let Some((first, rest)) = path.split_first() else { return new };
    match (first, v.map(|v| &**peel(v))) {
        (Proj::Field(POSITION, _), Some(_)) if let Elem(p, _) = &**bare(v.unwrap()) => {
            Rc::new(Elem(p.clone(), new))
        }
        (Proj::Field(..), Some(Elem(..) | Ptr(_))) => replace(v, rest, new),
        (Proj::Field(i, _), Some(Agg(n, k, d, f))) => {
            let mut f = f.clone();
            while f.len() <= *i {
                f.push(opaque("uninit"))
            }
            f[*i] = replace(Some(&f[*i]), rest, new);
            Rc::new(Agg(n.clone(), *k, *d, f))
        }
        (Proj::Field(i, _), base) if base.is_none() || matches!(base, Some(Opaque(_))) => {
            let mut f: Vec<V> = (0..=*i).map(|_| opaque("uninit")).collect();
            f[*i] = replace(None, rest, new);
            Rc::new(Agg("?".into(), 0, 0, f))
        }
        (Proj::Variant(_), _) => replace(v, rest, new),
        (Proj::Index(i), Some(Agg(n, k, d, f)))
            if n == "[]" && as_int(i).is_some_and(|i| (i as usize) < f.len()) =>
        {
            let (i, mut f) = (as_int(i).unwrap() as usize, f.clone());
            f[i] = replace(Some(&f[i]), rest, new);
            Rc::new(Agg(n.clone(), *k, *d, f))
        }
        (Proj::Index(i), Some(_)) => {
            let old = index(v.unwrap(), i);
            Rc::new(Store(v.unwrap().clone(), i.clone(), replace(Some(&old), rest, new)))
        }
        _ => opaque("partial write"),
    }
}
/// The length of an array or slice; writes to elements never change it.
pub fn len(v: &V) -> V {
    if !spend() {
        return opaque("gave up");
    }
    opened(v);
    match &**peel(v) {
        Agg(n, _, _, f) if n == "[]" => int(f.len() as i128),
        Store(a, ..) | LoopVar(_, _, _, a, _) => len(a),
        Call(n, x) if n == "repeat" => x[1].clone(),
        Ite(c, a, b) => ite(c, len(a), len(b)),
        _ => Rc::new(Len(v.clone())),
    }
}
pub fn binary(op: &'static str, a: V, b: V) -> V {
    // Integers only: `x + 0.0` is not `x` for `x == -0.0`.
    match (op, as_int(&a), as_int(&b)) {
        ("+", Some(0), _) | ("*", Some(1), _) => return b,
        ("+" | "-", _, Some(0)) | ("*" | "/", _, Some(1)) => return a,
        _ => {}
    }
    if let (Some(x), Some(y)) = (as_int(&a), as_int(&b)) {
        let small = |z: i128| (0..1 << 62).contains(&z);
        let r = match op {
            "+" => x + y,
            "-" => x - y,
            "*" => x.checked_mul(y).unwrap_or(-1),
            "/" if y != 0 => x / y,
            "%" if y != 0 => x % y,
            "&" => x & y,
            "<<" if y < 62 => x << y,
            ">>" if y < 62 => x >> y,
            _ => -1,
        };
        match op {
            "==" => return boolean(x == y),
            "!=" => return boolean(x != y),
            "<" => return boolean(x < y),
            "<=" => return boolean(x <= y),
            ">" => return boolean(x > y),
            ">=" => return boolean(x >= y),
            _ if small(x) && small(y) && small(r) => return int(r),
            _ => {}
        }
    }
    if let ("+", Some(k @ ..0)) = (op, as_int(&b)) {
        return binary("-", a, int(-k));
    }
    // Pointers into the same array compare by position.
    if matches!(op, "==" | "!=") {
        let at = |v: &V| {
            if let Elem(p, i) = &**bare(v) {
                (peel(p).clone(), i.clone(), true)
            } else {
                (bare(v).clone(), int(0), false)
            }
        };
        let ((p, i, e), (q, j, f)) = (at(&a), at(&b));
        if (e || f) && same(&p, &q) {
            return binary(op, i, j);
        }
    }
    Rc::new(Bin(op, a, b))
}
