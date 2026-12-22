//! What must hold for the calculation to finish. The paths that do not return are not followed;
//! the conditions that keep the program off them are recorded.
use super::*;

/// How much was recorded at some point, to forget what an abandoned attempt adds.
#[derive(Clone, Copy)]
pub(super) struct Mark {
    loops: usize,
    checks: usize,
    overflows: usize,
    named: usize,
}

impl Walker<'_> {
    pub(super) fn mark(&self) -> Mark {
        Mark {
            loops: self.loops.len(),
            checks: self.checks.len(),
            overflows: self.overflows.len(),
            named: self.named.len(),
        }
    }
    pub(super) fn back_to(&mut self, m: Mark) {
        self.loops.truncate(m.loops);
        self.checks.truncate(m.checks);
        self.overflows.truncate(m.overflows);
        self.named.truncate(m.named);
    }
    /// The program stops here unless `needs` holds.
    fn check(&mut self, f: &Frame, needs: V, why: String, span: &rustc_public::ty::Span) {
        let needs = self.path.iter().fold(needs, |v, p| assume(&v, p, true));
        if as_bool(&needs) == Some(true) {
            return;
        }
        // `n - 2 < n`: that the difference is not negative is a check of its own.
        if let Bin("<", a, n) = &*needs {
            if matches!(&**peel(a), Bin("-", m, k) if same(m, n) && as_int(k).is_some_and(|k| k > 0))
            {
                return;
            }
        }
        let is_std =
            |i: &&Instance| matches!(i.def.krate().name.as_str(), "core" | "alloc" | "std");
        let deep = self.active.iter().rev().take_while(is_std).count() > 3;
        let under = self.path.iter().filter(|p| as_bool(p) != Some(true)).cloned().collect();
        // Inside std, the place that matters is where the user's code called it.
        let at = if f.user || self.site.is_empty() { f.at(span) } else { self.site.clone() };
        self.checks.push(Check { needs, under, why, at, deep })
    }
    /// A branch to block `b`, from which nothing returns, is taken unless `needs` holds.
    pub(super) fn stop(
        &mut self,
        f: &Frame,
        s: &State,
        b: usize,
        needs: V,
        span: &rustc_public::ty::Span,
    ) {
        if as_bool(&needs) == Some(true) {
            return;
        }
        if let Some(why) = self.end_of(f, s, b) {
            self.check(f, needs, why, span)
        }
    }
    /// How the program stops when it gets to block `b`: the message, or what it calls.
    /// `None` if the compiler knows that it never gets there.
    fn end_of(&mut self, f: &Frame, s: &State, b: usize) -> Option<String> {
        let (mut todo, mut seen, mut said) = (vec![b], HashSet::new(), vec![]);
        while let Some(b) = todo.pop() {
            if b == RETURN || !seen.insert(b) {
                continue;
            }
            let block = &f.body.blocks[b];
            let mut given = vec![];
            for st in &block.statements {
                if let StatementKind::Assign(_, Rvalue::Use(o, _) | Rvalue::Cast(_, o, _)) =
                    &st.kind
                {
                    given.push(o)
                }
            }
            if let TerminatorKind::Call { args, .. } = &block.terminator.kind {
                given.extend(args)
            }
            for o in given {
                let v = match o {
                    Operand::Constant(c) => self.constant(&c.const_),
                    Operand::Copy(p) | Operand::Move(p) => {
                        load(s, &Loc { key: (f.id, p.local), path: vec![] })
                    }
                    _ => continue,
                };
                said.extend(message(&v).filter(|m| !said.contains(m)))
            }
            if let TerminatorKind::Call { func, target: None, .. } = &block.terminator.kind {
                let name = match func.ty(f.body.locals()).unwrap().kind().rigid() {
                    Some(RigidTy::FnDef(d, _)) => short(&d.name()),
                    _ => "a call that never returns".into(),
                };
                return Some(if said.is_empty() { name } else { said.join(" ") });
            }
            todo.extend(block.terminator.successors());
        }
        None
    }
    pub(super) fn assertion(
        &mut self,
        f: &Frame,
        s: &State,
        cond: &Operand,
        expected: bool,
        msg: &AssertMessage,
        span: &rustc_public::ty::Span,
    ) {
        match msg {
            AssertMessage::BoundsCheck { len, index } => {
                let (n, i) = (self.operand(f, s, len), self.operand(f, s, index));
                self.check(f, binary("<", i, n), "index".into(), span)
            }
            AssertMessage::Overflow(op, a, b) => {
                let unsigned = a
                    .ty(f.body.locals())
                    .is_ok_and(|t| matches!(t.kind().rigid(), Some(RigidTy::Uint(_))));
                let (a, b) = (self.operand(f, s, a), self.operand(f, s, b));
                if matches!(op, BinOp::Sub) && unsigned {
                    return self.check(f, binary(">=", a, b), "would be negative".into(), span);
                }
                // Something larger of the same type exists.
                let below = |p: &V| matches!(&**peel(p), Bin("<", x, _) if same(x, &a));
                let step = matches!(op, BinOp::Add) && as_int(&b) == Some(1);
                if step && self.path.iter().any(below) {
                    return;
                }
                let v = self.binop(op, a, b);
                if as_int(&v).is_none() {
                    self.overflows.push(v)
                }
            }
            AssertMessage::OverflowNeg(_)
            | AssertMessage::DivisionByZero(_)
            | AssertMessage::RemainderByZero(_) => {
                let c = self.operand(f, s, cond);
                let needs = if expected { c } else { not(c) };
                let why = msg.description().unwrap_or("arithmetic");
                self.check(f, needs, why.trim_start_matches("attempt to ").into(), span)
            }
            // Pointer checks of debug builds say nothing about the calculation.
            _ => {}
        }
    }
}
/// The text in a constant: a string, or the pieces of a format string.
fn message(v: &V) -> Option<String> {
    let v = match &**peel(v) {
        AddrOf(x) => peel(x).clone(),
        _ => peel(v).clone(),
    };
    match &*v {
        Text(t) if t.starts_with('"') => Some(t.clone()),
        Agg(n, _, _, x) if n == "[]" => {
            let bytes: Option<Vec<i128>> = x.iter().map(as_int).collect();
            let text: String = bytes?
                .iter()
                .map(|b| u8::try_from(*b).map_or('\0', char::from))
                .map(|c| if c == ' ' || c.is_ascii_graphic() { c } else { '\0' })
                .collect();
            let parts: Vec<&str> = text.split('\0').filter(|p| p.len() > 2).collect();
            (!parts.is_empty()).then(|| format!("{:?}", parts.join("…")))
        }
        Agg(_, _, _, x) => x.iter().find_map(message),
        _ => None,
    }
}
