//! Prints what reaches the result, once, in the order it is needed.
use std::collections::*;
use std::rc::Rc;

use E::*;

use crate::error::{self, Measured};
use crate::expr::*;
use crate::hazard;
use crate::walk::Calc;

pub fn show(name: &str, calc: &Calc, fold: bool, measured: Option<&Measured>) {
    let mut p = Printer {
        calc,
        measured,
        fold,
        hidden: vec![],
        uses: HashMap::new(),
        done: HashMap::new(),
        lets: HashMap::new(),
        taken: HashMap::new(),
        texts: HashMap::new(),
        printed: HashSet::new(),
        out: vec![],
        indent: 1,
        temps: 0,
    };
    for n in &calc.params {
        p.unique(n);
    }
    p.count(&calc.result);
    for (_, v) in &calc.outs {
        p.count(v)
    }
    let mut results = vec![];
    if !matches!(&*calc.result, Agg(n, ..) if n == "()") {
        let s = p.expr(&calc.result);
        results.push(p.text(format!("  RESULT = {s}"), "", &calc.result))
    }
    for (n, v) in &calc.outs {
        if !matches!(&**v, Sym(s) if s == n)
            && !matches!(copied(v).as_deref(), Some(Sym(s)) if s == n)
        {
            let s = p.expr(v);
            results.push(p.text(format!("  *{n} = {s}"), "", v))
        }
    }
    let head = format!("fn {name}({})", calc.params.join(", "));
    println!(
        "\n{head}{}",
        if measured.is_some() { "   (left: correct digits, the fewest found)" } else { "" }
    );
    let lines = std::mem::take(&mut p.out);
    for l in lines.iter().chain(&results) {
        println!("{l}")
    }
    // Asking for the name of something already printed adds no lines.
    for f in hazard::find(calc, &mut |v| p.expr(v)) {
        println!("  !! {f}")
    }
    if let Some(m) = measured {
        for l in &m.summary {
            println!("  {l}")
        }
        for l in error::blame(calc, m, &mut |v| p.expr(v)) {
            println!("    {l}")
        }
    }
    if !p.hidden.is_empty() {
        println!("  -- {} index lines hidden by --fold: {}", p.hidden.len(), p.hidden.join(", "))
    }
    let notes: Vec<String> = calc
        .notes
        .iter()
        .map(|(n, k)| if *k > 1 { format!("{n} (x{k})") } else { n.clone() })
        .collect();
    println!(
        "  -- {} calls opened; assumes no panic, no integer overflow, every loop ends{}",
        calc.calls,
        if notes.is_empty() {
            String::new()
        } else {
            format!("; NOT MODELLED: {}", notes.join(", "))
        }
    );
}

struct Printer<'a> {
    calc: &'a Calc,
    measured: Option<&'a Measured>,
    fold: bool,
    hidden: Vec<String>,
    uses: HashMap<*const E, usize>,
    done: HashMap<*const E, String>,
    lets: HashMap<usize, String>,
    taken: HashMap<String, usize>,
    texts: HashMap<String, String>,
    printed: HashSet<usize>,
    out: Vec<String>,
    indent: usize,
    temps: usize,
}
impl Printer<'_> {
    fn count(&mut self, v: &V) {
        let n = self.uses.entry(Rc::as_ptr(v)).or_default();
        *n += 1;
        if *n > 1 {
            return;
        }
        for k in kids(v) {
            self.count(&k)
        }
        if let LoopVar(l, i, ..) = &**v {
            let r = &self.calc.loops[*l];
            for v in [&r.vars[*i].0, &r.vars[*i].1, &r.cond] {
                self.count(v)
            }
        }
    }
    fn unique(&mut self, n: &str) -> String {
        let c = self.taken.entry(n.into()).or_default();
        *c += 1;
        if *c == 1 { n.into() } else { format!("{n}'{c}") }
    }
    fn line(&mut self, text: String, at: &str, v: Option<&V>) {
        let text = format!("{}{text}", "  ".repeat(self.indent));
        let text = match v {
            Some(v) => self.text(text, at, v),
            None => {
                let margin = if self.measured.is_some() { "      " } else { "" };
                let s = if at.is_empty() { text } else { format!("{text:<56} ← {at}") };
                format!("{margin}{s}")
            }
        };
        self.out.push(text)
    }
    /// A line that gives the value `v`: with its worst accuracy, if that was measured.
    fn text(&self, text: String, at: &str, v: &V) -> String {
        let s = if at.is_empty() { text } else { format!("{text:<56} ← {at}") };
        let Some(m) = self.measured else { return s.trim_end().to_string() };
        // On the left, where long lines cannot push it out of its column.
        let s = match m.stats.get(&Rc::as_ptr(peel(v))) {
            Some(d) if d.digits.is_finite() => format!("{:>6.1}{s}", d.digits),
            _ => format!("{:6}{s}", ""),
        };
        s.trim_end().to_string()
    }
    /// In parentheses unless it reads as one unit.
    fn unit(&mut self, v: &V) -> String {
        let s = self.expr(v);
        if matches!(&**v, Bin(..) | Ite(..) | Cast(..)) && !self.done.contains_key(&Rc::as_ptr(v)) {
            format!("({s})")
        } else {
            s
        }
    }
    fn list(&mut self, x: &[V]) -> String {
        x.iter().map(|v| self.expr(v)).collect::<Vec<_>>().join(", ")
    }
    fn expr(&mut self, v: &V) -> String {
        if let Some(n) = self.done.get(&Rc::as_ptr(v)) {
            return n.clone();
        }
        let s = self.render(v);
        let shared = self.uses.get(&Rc::as_ptr(v)).is_some_and(|n| *n > 1);
        // Whatever is long gets a name when it is used twice, or the text doubles at every step.
        let named = match &**v {
            Let(_) | LoopVar(..) | AddrOf(_) | Ptr(_) | Elem(..) => false,
            Bin(..) | Ite(..) | Call(..) | Cast(..) => s.len() > if shared { 24 } else { 240 },
            _ => shared && s.len() > 60,
        };
        if named {
            self.temps += 1;
            let t = format!("t{}", self.temps);
            self.line(format!("{t} = {s}"), "", Some(v));
            self.done.insert(Rc::as_ptr(v), t.clone());
            return t;
        }
        s
    }
    /// The text of `v` itself, without giving it a name.
    fn render(&mut self, v: &V) -> String {
        if let Some(n) = self.done.get(&Rc::as_ptr(v)) {
            return n.clone();
        }
        match &**v {
            Sym(n) | Text(n) => n.clone(),
            E::Num(n) => match n {
                Lit::F64(x) if *x == f64::EPSILON => "EPSILON".into(),
                Lit::F64(x) => format!("{x:?}"),
                Lit::F32(x) => format!("{x:?}f32"),
                Lit::Int(i) => i.to_string(),
                Lit::Bool(b) => b.to_string(),
            },
            Bin(o @ ("==" | "!="), a, b)
                if matches!(&**peel(a), Discr(..)) && as_int(b).is_some() =>
            {
                let Discr(x, names) = &**peel(a) else { unreachable!() };
                let name = names
                    .iter()
                    .find(|n| Some(n.0) == as_int(b))
                    .map_or_else(|| as_int(b).unwrap().to_string(), |n| n.1.clone());
                format!("({} is{} {name})", self.expr(x), if *o == "==" { "" } else { " not" })
            }
            Bin(o, a, b) => {
                let (a, b) = (self.unit(a), self.unit(b));
                format!("{a} {o} {b}")
            }
            Neg(a) => format!("-{}", self.unit(a)),
            Not(a) => format!("!{}", self.unit(a)),
            Cast(t, a) => {
                let t = match t {
                    Scalar::F64 => "f64",
                    Scalar::F32 => "f32",
                    Scalar::Int { name, .. } | Scalar::Other(name) => name,
                };
                format!("{} as {t}", self.unit(a))
            }
            Bits(_, a) => format!("bits({})", self.expr(a)),
            Agg(..) if copied(v).is_some() => self.expr(&copied(v).unwrap()),
            Agg(n, _, _, x) if n == "[]" && x.len() > 12 => {
                format!("[{}, … {} values]", self.list(&x[..3]), x.len())
            }
            Agg(n, _, _, x) => {
                let x = self.list(x);
                match n.as_str() {
                    "[]" => format!("[{x}]"),
                    "(,)" | "?" | "()" => format!("({x})"),
                    n => format!("{n}({x})"),
                }
            }
            Ptr(_) => "&…".into(),
            Elem(p, i) => {
                let (p, i) = (self.unit(p), self.expr(i));
                format!("&{p}[{i}]")
            }
            AddrOf(a) | Deref(a) | Down(a, _) => self.unit(a),
            Field(a, _, n) => format!("{}.{n}", self.unit(a)),
            Index(a, i) => {
                let (a, i) = (self.unit(a), self.expr(i));
                format!("{a}[{i}]")
            }
            Store(a, i, x) => {
                let (a, i, x) = (self.expr(a), self.expr(i), self.expr(x));
                format!("{a} with [{i}] = {x}")
            }
            Len(a) => format!("len({})", self.expr(a)),
            Discr(a, _) => format!("variant({})", self.expr(a)),
            Call(n, x) => {
                let x = self.list(x);
                format!("{n}({x})")
            }
            Ite(c, a, b) => {
                let (c, a, b) = (self.expr(c), self.expr(a), self.expr(b));
                format!("if {c} {{ {a} }} else {{ {b} }}")
            }
            Let(b) => {
                if let Some(n) = self.lets.get(&b.id) {
                    return n.clone();
                }
                let s = self.render(&b.val);
                // Names are never reused, so equal text is an equal value: print it once.
                let known = if self.done.contains_key(&Rc::as_ptr(&b.val)) {
                    Some(s.clone())
                } else {
                    self.texts.get(&s).cloned()
                };
                let n = known.unwrap_or_else(|| {
                    let n = self.unique(&b.name);
                    // Integers and their conversions to float.
                    let index = is_int(&b.val) || matches!(&*b.val, Cast(_, a) if is_int(a));
                    if self.fold && index {
                        self.hidden.push(n.clone())
                    } else {
                        self.line(format!("{n} = {s}"), &b.at, Some(&b.val));
                    }
                    self.texts.insert(s, n.clone());
                    n
                });
                self.lets.insert(b.id, n.clone());
                self.done.insert(Rc::as_ptr(&b.val), n.clone());
                n
            }
            LoopVar(l, _, n, ..) => {
                self.print_loop(*l);
                format!("{n}@L{}", l + 1)
            }
            Opaque(n) => format!("⟨{n}⟩"),
            Never => "⟨impossible⟩".into(),
        }
    }
    fn print_loop(&mut self, l: usize) {
        if !self.printed.insert(l) {
            return;
        }
        let r = &self.calc.loops[l];
        // Only the variables that the result or the stopping test depend on.
        let (mut need, mut seen) = (BTreeSet::new(), HashSet::new());
        let mut todo = vec![r.cond.clone()];
        for (i, v) in r.vars.iter().enumerate() {
            if self.uses.contains_key(&Rc::as_ptr(&v.1)) {
                need.insert(i);
                todo.push(v.1.clone())
            }
        }
        while let Some(v) = todo.pop() {
            if !seen.insert(Rc::as_ptr(&v)) {
                continue;
            }
            if let LoopVar(m, i, ..) = &*v {
                if *m == l {
                    if need.insert(*i) {
                        todo.push(r.vars[*i].1.clone())
                    }
                } else {
                    let q = &self.calc.loops[*m];
                    todo.extend([q.vars[*i].0.clone(), q.vars[*i].1.clone(), q.cond.clone()])
                }
            }
            todo.extend(kids(&v));
        }
        need.retain(|i| !matches!(&*r.vars[*i].1, Opaque(_)));
        let init: Vec<String> = need
            .iter()
            .map(|i| format!("{} = {}", r.names[*i], self.expr(&r.vars[*i].0)))
            .collect();
        // What does not change in the loop is printed before it.
        let (mut todo, mut seen, mut memo) = (vec![r.cond.clone()], HashSet::new(), HashMap::new());
        todo.extend(need.iter().map(|i| r.vars[*i].1.clone()));
        while let Some(v) = todo.pop() {
            if !seen.insert(Rc::as_ptr(&v)) {
                continue;
            }
            if matches!(&*v, Let(_) | LoopVar(..)) && !self.varies(&v, l, &mut memo) {
                self.expr(&v);
            } else {
                todo.extend(kids(&v))
            }
        }
        // Inside, a new value of loop variable `x` is printed as `x'2`, not as a second `x`.
        for i in &need {
            self.taken.entry(r.names[*i].clone()).or_insert(1);
        }
        self.line(format!("loop L{} from {}", l + 1, init.join(", ")), &r.at, None);
        self.indent += 1;
        let c = self.expr(&r.cond);
        self.line(format!("while {c}"), "", None);
        for i in need {
            let next = &r.vars[i].1;
            let direct = match &**next {
                Let(b) if !self.lets.contains_key(&b.id) => Some(b.clone()),
                _ => None,
            };
            let s = match direct {
                Some(b) => {
                    let s = self.render(&b.val);
                    self.line(format!("{} ← {s}", r.names[i]), &b.at, Some(&b.val));
                    continue;
                }
                None => self.expr(next),
            };
            self.line(format!("{} ← {s}", r.names[i]), "", Some(next));
        }
        self.indent -= 1;
    }
    fn varies(&self, v: &V, l: usize, memo: &mut HashMap<*const E, bool>) -> bool {
        if let Some(b) = memo.get(&Rc::as_ptr(v)) {
            return *b;
        }
        memo.insert(Rc::as_ptr(v), false);
        let b = match &**v {
            LoopVar(m, ..) if *m == l => true,
            LoopVar(m, i, ..) => {
                let r = &self.calc.loops[*m];
                [&r.vars[*i].0, &r.vars[*i].1, &r.cond].into_iter().any(|v| self.varies(v, l, memo))
            }
            _ => kids(v).iter().any(|k| self.varies(k, l, memo)),
        };
        memo.insert(Rc::as_ptr(v), b);
        b
    }
}
