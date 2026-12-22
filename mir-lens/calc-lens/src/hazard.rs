//! Patterns that lose floating-point accuracy, looked up in the composed expression.
//! Each is a question for the reviewer: whether it matters depends on the values.
use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;

use E::*;

use crate::expr::*;
use crate::walk::Calc;

pub fn find(calc: &Calc, show: &mut dyn FnMut(&V) -> String) -> BTreeSet<String> {
    let mut h = Hunt { calc, show, seen: HashSet::new(), found: BTreeSet::new() };
    h.visit(&calc.result, "");
    for (_, v) in &calc.outs {
        h.visit(v, "")
    }
    h.found
}
struct Hunt<'a> {
    calc: &'a Calc,
    show: &'a mut dyn FnMut(&V) -> String,
    seen: HashSet<*const E>,
    found: BTreeSet<String>,
}

/// Known to be a float without type information: float constants, float functions, or arithmetic on them.
fn squared(v: &V) -> Option<V> {
    if let Bin("*", a, b) = &**peel(v) { same(a, b).then(|| peel(a).clone()) } else { None }
}
fn is_int(v: &V) -> bool {
    match &**peel(v) {
        E::Num(Lit::Int(_)) | Len(_) => true,
        Cast(Scalar::Int { .. }, _) => true,
        Bin("+" | "-" | "*" | "/" | "%", a, b) => is_int(a) || is_int(b),
        _ => false,
    }
}
fn one(v: &V) -> bool {
    matches!(&**peel(v), E::Num(Lit::F64(x)) if *x == 1.0)
        || matches!(&**peel(v), E::Num(Lit::F32(x)) if *x == 1.0)
}
fn call<'a>(v: &'a V, name: &str) -> Option<&'a V> {
    if let Call(n, x) = &**peel(v) {
        if n == name {
            return x.first();
        }
    }
    None
}
fn has(v: &V, depth: usize, test: &dyn Fn(&V) -> bool) -> bool {
    depth > 0 && (test(v) || kids(v).iter().any(|k| has(k, depth - 1, test)))
}

impl Hunt<'_> {
    fn add(&mut self, what: String, at: &str) {
        self.found.insert(if at.is_empty() { what } else { format!("{what}  [{at}]") });
    }
    fn visit(&mut self, v: &V, at: &str) {
        if !self.seen.insert(Rc::as_ptr(v)) {
            return;
        }
        match &**v {
            Let(b) => return self.visit(&b.val, &b.at),
            LoopVar(l, i, ..) => {
                let r = &self.calc.loops[*l];
                self.criterion(r);
                self.visit(&r.cond, &r.at);
                self.visit(&r.vars[*i].0, at);
                return self.visit(&r.vars[*i].1, &r.at);
            }
            Bin("*", a, b) => {
                for (q, by) in [(a, b), (b, a)] {
                    let mut parts = vec![q.clone()];
                    if let Bin("+" | "-", x, y) = &**peel(q) {
                        parts.extend([x.clone(), y.clone()])
                    }
                    if parts
                        .iter()
                        .any(|p| matches!(&**peel(p), Bin("/", _, d) if same(d, by) && !is_int(d)))
                    {
                        let d = (self.show)(by);
                        self.add(format!("divided by `{d}`, then multiplied back"), at)
                    }
                }
            }
            Bin("-", a, b) => {
                if let Bin("+", x, y) = &**peel(a) {
                    for (x, y) in [(x, y), (y, x)] {
                        if same(x, b) && !is_int(b) && !is_int(y) {
                            let (x, y) = ((self.show)(x), (self.show)(y));
                            self.add(
                                format!("`{y}` was just added to `{x}`, then `{x}` is subtracted"),
                                at,
                            )
                        }
                    }
                }
                if call(a, "exp").is_some() && one(b) {
                    self.add("`exp(x) - 1` cancels near 0 (`exp_m1`)".into(), at)
                }
                if one(a) && call(b, "cos").is_some() {
                    self.add("`1 - cos(x)` cancels near 0 (`2 sin²(x/2)`)".into(), at)
                }
                if let (Some(x), Some(y)) = (squared(a), squared(b)) {
                    let (x, y) = ((self.show)(&x), (self.show)(&y));
                    self.add(format!("difference of squares of `{x}` and `{y}` cancels when they are close (`(a - b) * (a + b)`)"), at)
                }
            }
            Bin("+", a, b) => {
                for (x, r) in [(a, b), (b, a)] {
                    if let Some(Bin("+" | "-", p, q)) = call(r, "sqrt").map(|r| &**peel(r)) {
                        if [p, q].iter().any(|p| squared(p).is_some_and(|s| same(&s, x)))
                            && call(x, "abs").is_none()
                        {
                            self.add("`x + sqrt(x*x + c)` cancels when `x` is negative".into(), at)
                        }
                    }
                }
            }
            Call(n, x) if n == "ln" => {
                if matches!(&**peel(&x[0]), Bin("+" | "-", ..)) {
                    self.add(
                        "`ln` of a sum loses digits when the sum is near 1 (`ln_1p`)".into(),
                        at,
                    )
                }
            }
            _ => {}
        }
        for k in kids(v) {
            self.visit(&k, at)
        }
    }
    /// Does the loop stop on a computed difference? That difference is noisiest exactly when it is smallest.
    fn criterion(&mut self, r: &LoopRec) {
        let float_test = |v: &V| matches!(&**v, Bin("<" | "<=" | ">" | ">=", a, b) if [a, b].iter().any(|x| !is_int(x) && has(x, 4, &|v| matches!(&**v, Bin("-", x, y) if !is_int(x) && !is_int(y)))));
        if has(&r.cond, 10, &float_test) {
            let at = r.at.clone();
            self.add(
                "stopping test on a rounded difference: its error is largest at convergence".into(),
                &at,
            )
        }
    }
}
