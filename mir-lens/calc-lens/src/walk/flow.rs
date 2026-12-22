//! Control flow: branches meet again, loops are unrolled or become recurrences.
use super::*;

impl Walker<'_> {
    pub(super) fn merge(exits: Exits) -> Exits {
        let mut by: BTreeMap<usize, Vec<(V, State)>> = BTreeMap::new();
        for (b, c, s) in exits {
            by.entry(b).or_default().push((c, s))
        }
        by.into_iter()
            .map(|(b, v)| {
                let mut it = v.into_iter().rev();
                let (mut cond, mut s) = it.next().unwrap();
                for (c, other) in it {
                    for (k, v) in other {
                        let new = match s.get(&k) {
                            Some(w) if Rc::ptr_eq(&v, w) => continue,
                            Some(w) => ite(&c, v, w.clone()),
                            None => v,
                        };
                        s.insert(k, new);
                    }
                    cond = or(c, cond);
                }
                (b, cond, s)
            })
            .collect()
    }
    /// Continues every exit until one of `stops`.
    pub(super) fn resume(&mut self, f: &Frame, exits: Exits, stops: &HashSet<usize>) -> Exits {
        let mut out = vec![];
        for (b, c, s) in exits {
            self.path.push(c.clone());
            for (e, c2, s2) in self.exec(f, b, s, stops, false) {
                out.push((e, and(c.clone(), c2), s2))
            }
            self.path.pop();
        }
        Self::merge(out)
    }
    /// Runs from block `b` until `stops`. `inside` executes `b` itself even if it is a stop.
    pub(super) fn exec(
        &mut self,
        f: &Frame,
        mut b: usize,
        mut s: State,
        stops: &HashSet<usize>,
        mut inside: bool,
    ) -> Exits {
        loop {
            if !spend() {
                return vec![];
            }
            if !std::mem::take(&mut inside) {
                if b == RETURN || stops.contains(&b) {
                    return vec![(b, boolean(true), s)];
                }
                if !f.cfg.returns.contains(&b) {
                    self.stop(f, &s, b, boolean(false), &f.body.span);
                    return vec![];
                }
                if f.cfg.loops.contains_key(&b) && !f.active.borrow().contains(&b) {
                    let exits = self.run_loop(f, b, s, stops);
                    return self.resume(f, exits, stops);
                }
            }
            let body = f.body.clone();
            let block = &body.blocks[b];
            for st in &block.statements {
                match &st.kind {
                    StatementKind::Assign(p, r) => {
                        let v = self.rvalue(f, &s, r);
                        self.write(f, &mut s, p, v, &st.source_info.span)
                    }
                    StatementKind::StorageDead(l) => {
                        s.remove(&(f.id, *l));
                    }
                    StatementKind::SetDiscriminant { .. } => self.note("SetDiscriminant"),
                    StatementKind::Intrinsic(NonDivergingIntrinsic::CopyNonOverlapping(_)) => {
                        self.note("memcpy")
                    }
                    _ => {}
                }
            }
            match &block.terminator.kind {
                TerminatorKind::Goto { target } | TerminatorKind::Drop { target, .. } => {
                    b = *target
                }
                TerminatorKind::Assert { cond, expected, msg, target, .. } => {
                    let span = &block.terminator.source_info.span;
                    self.assertion(f, &s, cond, *expected, msg, span);
                    b = *target
                }
                TerminatorKind::Return => b = RETURN,
                TerminatorKind::Call { func, args, destination, target, .. } => {
                    let Some(target) = target else { return vec![] };
                    if f.user {
                        self.site = f.at(&block.terminator.source_info.span)
                    }
                    let types: Vec<Ty> =
                        args.iter().map(|o| o.ty(body.locals()).unwrap()).collect();
                    let args: Vec<V> = args.iter().map(|o| self.operand(f, &s, o)).collect();
                    let result = match func.ty(body.locals()).unwrap().kind().rigid() {
                        Some(RigidTy::FnDef(d, g)) => match Instance::resolve(*d, g) {
                            Ok(i) => self.call(d.krate().name, i, args, &types, &mut s),
                            Err(_) => {
                                self.note("unresolved call");
                                Some(opaque("call"))
                            }
                        },
                        _ => {
                            self.note("call through a function pointer");
                            Some(self.closed("indirect".into(), args, &types, &mut s))
                        }
                    };
                    let Some(v) = result else { return vec![] };
                    self.write(f, &mut s, destination, v, &block.terminator.source_info.span);
                    b = *target;
                }
                TerminatorKind::SwitchInt { discr, targets } => {
                    let (v, ty) = (self.operand(f, &s, discr), discr.ty(body.locals()).unwrap());
                    let (mut arms, mut rest) = (vec![], boolean(true));
                    for (x, t) in targets.branches() {
                        // What earlier branches already decided is not asked again.
                        let c = is(&v, &ty, x);
                        let c = self.path.iter().fold(c, |c, p| assume(&c, p, true));
                        rest = and(rest, not(c.clone()));
                        arms.push((c, t))
                    }
                    arms.push((rest, targets.otherwise()));
                    for (c, t) in arms.iter().filter(|(_, t)| !f.cfg.returns.contains(t)) {
                        let span = &block.terminator.source_info.span;
                        self.stop(f, &s, *t, not(c.clone()), span)
                    }
                    arms.retain(|(c, t)| as_bool(c) != Some(false) && f.cfg.returns.contains(t));
                    if arms.is_empty() {
                        return vec![];
                    }
                    if arms.len() == 1 {
                        b = arms[0].1;
                        continue;
                    }
                    // Run the arms to where they meet again, then go on once with the merged state.
                    let meet =
                        f.cfg.ipdom.get(&b).copied().filter(|j| *j != RETURN && !stops.contains(j));
                    let mut until = stops.clone();
                    until.extend(meet);
                    let mut out = vec![];
                    for (c, t) in arms {
                        self.path.push(c.clone());
                        for (e, c2, s2) in self.exec(f, t, s.clone(), &until, false) {
                            out.push((e, and(c.clone(), c2), s2))
                        }
                        self.path.pop();
                    }
                    let mut out = Self::merge(out);
                    if out.len() == 1 && Some(out[0].0) == meet {
                        let (j, _, merged) = out.pop().unwrap();
                        b = j;
                        s = merged;
                        continue;
                    }
                    return self.resume(f, out, stops);
                }
                _ => return vec![],
            }
        }
    }
    /// Runs the loop headed by `h`; the result says where it is left, and in which state.
    pub(super) fn run_loop(
        &mut self,
        f: &Frame,
        h: usize,
        start: State,
        stops: &HashSet<usize>,
    ) -> Exits {
        let mut until = stops.clone();
        until.insert(h);
        for b in &f.cfg.loops[&h] {
            until.extend(
                f.body.blocks[*b]
                    .terminator
                    .successors()
                    .into_iter()
                    .filter(|t| !f.cfg.loops[&h].contains(t)),
            )
        }
        f.active.borrow_mut().insert(h);
        let exits = self
            .unroll(f, h, &start, &until)
            .unwrap_or_else(|| self.summarise(f, h, start, &until));
        f.active.borrow_mut().remove(&h);
        exits
    }
    pub(super) fn unroll(
        &mut self,
        f: &Frame,
        h: usize,
        start: &State,
        until: &HashSet<usize>,
    ) -> Option<Exits> {
        let key = (f.at(&f.body.span), h);
        if self.failed_unrolls.get(&key).is_some_and(|n| *n >= 2) {
            return None;
        }
        let (mark, notes, calls) = (self.mark(), self.notes.clone(), self.calls);
        let (mut s, mut path, mut out) = (start.clone(), boolean(true), vec![]);
        let all = left();
        for _ in 0..UNROLL {
            let mut again = None;
            for (b, c, s1) in Self::merge(self.exec(f, h, s.clone(), until, true)) {
                if b == h { again = Some((c, s1)) } else { out.push((b, and(path.clone(), c), s1)) }
            }
            let Some((c, s1)) = again else { return Some(Self::merge(out)) };
            // A loop that may go on for as long as its data does: eight more rounds are only worth
            // a try if they are cheap.
            if as_bool(&c) != Some(true) && all - left() > COSTLY {
                self.back_to(mark);
                self.notes = notes;
                self.calls = calls;
                return None;
            }
            path = and(path, c);
            s = s1;
        }
        *self.failed_unrolls.entry(key).or_default() += 1;
        self.back_to(mark);
        self.notes = notes;
        self.calls = calls;
        None
    }
    /// Replaces everything the loop changes by loop variables and runs the body once.
    pub(super) fn summarise(
        &mut self,
        f: &Frame,
        h: usize,
        start: State,
        until: &HashSet<usize>,
    ) -> Exits {
        let id = self.loops.len();
        self.loops.push(LoopRec {
            at: f.at(&f.body.blocks[h].terminator.source_info.span),
            names: vec![],
            vars: vec![],
            cond: boolean(true),
        });
        let mark = self.mark();
        let mut changed: Vec<Loc> = vec![];
        loop {
            let (mut s, mut vars, mut names, mut vals, first) =
                (start.clone(), vec![], vec![], vec![], Rc::new(OnceCell::new()));
            for (n, l) in changed.iter().enumerate() {
                let mut name = if l.key.0 == f.id {
                    f.names.get(&l.key.1).cloned()
                } else if l.key.0 == 0 {
                    self.params.get(l.key.1).cloned()
                } else {
                    None
                }
                .unwrap_or_else(|| "i".into());
                for p in &l.path {
                    if let Proj::Field(i, n) = p {
                        if *i == POSITION {
                            continue;
                        }
                        name = format!("{name}.{n}")
                    }
                }
                let init = load(&start, l);
                let var: V = Rc::new(LoopVar(id, n, name.clone(), init.clone(), first.clone()));
                store(&mut s, l, var.clone());
                vals.push(var);
                vars.push(init);
                names.push(name);
            }
            let entry = s.clone();
            let mut exits = Self::merge(self.exec(f, h, s, until, true));
            let Some(i) = exits.iter().position(|x| x.0 == h) else { return exits };
            let (_, cond, end) = exits.remove(i);
            let mut more = vec![];
            for (k, v) in &entry {
                if let Some(w) = end.get(k) {
                    difference(v, w, &mut Loc { key: *k, path: vec![] }, &mut more)
                }
            }
            more.retain(|l| !changed.iter().any(|m| covers(m, l)));
            if more.is_empty() {
                let next: Vec<V> =
                    changed.iter().map(|l| assume(&load(&end, l), &cond, true)).collect();
                // The loop is taken to end, so its only way out needs no condition.
                if let [only] = &mut exits[..] {
                    only.1 = boolean(true)
                }
                let cond = self
                    .rotate(f, id, &cond, &mut exits, &changed, &vals, &vars, &next)
                    .unwrap_or(cond);
                let runs = at_entry(&cond, &vals, &vars);
                if !mentions(&runs, id) {
                    let _ = first.set(runs);
                }
                self.loops[id].vars = vars.into_iter().zip(next).collect();
                self.loops[id].names = names;
                self.loops[id].cond = cond;
                return exits;
            }
            self.back_to(mark);
            changed.retain(|l| !more.iter().any(|m| covers(m, l)));
            changed.extend(more);
            changed.sort_by_key(|l| (l.key, format!("{:?}", l.path)));
        }
    }

    /// A loop that tests the *new* values at its bottom, and is known to pass that test on entry,
    /// is a plain `while`. Returns its condition and restates the exit in terms of the final values.
    pub(super) fn rotate(
        &self,
        f: &Frame,
        id: usize,
        cond: &V,
        exits: &mut Exits,
        changed: &[Loc],
        vals: &[V],
        init: &[V],
        next: &[V],
    ) -> Option<V> {
        let [(out, _, end)] = &mut exits[..] else { return None };
        if !mentions(cond, id) {
            return None;
        }
        let settled = |v: &V| {
            next.iter()
                .zip(vals)
                .find(|(n, _)| mentions(n, id) && same(n, v))
                .map(|(_, var)| var.clone())
        };
        // Something of the last iteration that is not a new value: its variables would mean the wrong thing.
        let stale = |v: &V| {
            let hole = opaque("");
            let left = rewrite(
                v,
                &|v| next.iter().any(|n| mentions(n, id) && same(n, v)).then(|| hole.clone()),
                &mut HashMap::new(),
            );
            mentions(&left, id)
        };
        if stale(cond) || changed.iter().zip(next).any(|(l, n)| !same(&load(end, l), n)) {
            return None;
        }
        let test = rewrite(cond, &settled, &mut HashMap::new());
        let entry = self.path.iter().fold(at_entry(&test, vals, init), |v, p| assume(&v, p, true));
        if as_bool(&entry) != Some(true) {
            return None;
        }
        let used = f.mentioned_from(*out);
        let mut new = State::new();
        for (k, v) in end.iter() {
            if !stale(v) {
                new.insert(*k, rewrite(v, &settled, &mut HashMap::new()));
            } else if k.0 != f.id || used.contains(&k.1) {
                return None;
            }
        }
        for (l, v) in changed.iter().zip(vals) {
            store(&mut new, l, v.clone())
        }
        *end = new;
        Some(test)
    }
}

/// `v` with the loop variables `vals` at their values on entry.
pub(super) fn at_entry(v: &V, vals: &[V], init: &[V]) -> V {
    rewrite(
        v,
        &|v| vals.iter().position(|x| same(x, v)).map(|i| init[i].clone()),
        &mut HashMap::new(),
    )
}
