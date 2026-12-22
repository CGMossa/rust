//! Calls: opened, kept closed, or known to the lens.
use super::*;

impl Walker<'_> {
    pub(super) fn call(
        &mut self,
        krate: String,
        i: Instance,
        mut args: Vec<V>,
        types: &[Ty],
        s: &mut State,
    ) -> Option<V> {
        let full = i.name();
        let name = short(&full);
        if i.is_empty_shim() {
            return Some(unit());
        }
        let std = matches!(krate.as_str(), "core" | "alloc" | "std");
        if let Some(n) = i.intrinsic_name() {
            return Some(self.intrinsic(&n, args, types, s));
        }
        if krate.starts_with("rayon") {
            match (&name[..], &args[..]) {
                ("join", [a, b]) => {
                    let first = self.closure(a, &types[0], s)?;
                    let second = self.closure(b, &types[1], s)?;
                    return Some(Rc::new(Agg("(,)".into(), 0, 0, vec![first, second])));
                }
                ("current_num_threads", _) => return Some(self.closed(name, args, types, s)),
                _ => {}
            }
        }
        if self.closed.contains_key(&i) {
            return Some(self.closed(name, args, types, s));
        }
        let listed = |l: &[String]| l.iter().any(|x| *x == name);
        let too_deep = !std
            && self.opts.depth.is_some_and(|d| self.user_depth >= d)
            && !listed(&self.opts.expand);
        // By crate too: a user's own `mul_add` may well be `a * b + c`.
        let floats = (std || matches!(krate.as_str(), "num_traits" | "libm"))
            && types.iter().any(|t| t.kind().is_float());
        if listed(&self.opts.stop) || too_deep || (floats && LEAVES.contains(&name.as_str())) {
            return Some(self.closed(name, args, types, s));
        }
        // A function that calls itself is opened if it ends: with a constant to count down, as in
        // `power(x, 3)`, or if it does not get back to itself once more, as in `erf(-x)` for x < 0.
        // Otherwise it is shown as that call: opening it doubles the work at every level.
        let counts = args.iter().any(|a| matches!(&**peel(a), E::Num(Lit::Int(_))));
        let depth = if counts { 0 } else { self.active.iter().filter(|a| **a == i).count() };
        if self.stack > 200 || depth > 1 {
            self.again.insert(i);
            self.note(format!("recursion in {name}"));
            return Some(self.closed(name, args, types, s));
        }
        let source = self.sources.entry(i).or_insert_with(|| {
            let known = !matches!(i.kind, InstanceKind::Virtual { .. });
            known.then(|| i.body()).flatten().map(Source::new)
        });
        let Some(source) = source.clone() else {
            self.note(format!("no source for {name}"));
            return Some(self.closed(name, args, types, s));
        };
        // Closures are called with their arguments packed in a tuple.
        let want = source.body.arg_locals().len();
        let packed = matches!(i.ty().kind().rigid(), Some(RigidTy::Closure(..)))
            && args.len() == 2
            && want == 2
            && types[1] != source.body.arg_locals()[1].ty;
        if packed {
            if let Agg(_, _, _, x) = &**peel(&args[1]) {
                if let [x] = &x[..] {
                    args[1] = x.clone()
                }
            }
        }
        if args.len() != want {
            if let Some(Agg(_, _, _, x)) = args.last().map(|v| &**peel(v)) {
                if args.len() - 1 + x.len() == want {
                    let x = x.clone();
                    args.pop();
                    args.extend(x)
                }
            }
        }
        if args.len() != want {
            self.note(format!("argument count of {name}"));
            return Some(opaque(name));
        }
        self.calls += 1;
        self.user_depth += !std as usize;
        charge(CALL);
        self.active.push(i);
        // Closures write to what they captured, so they can not be replaced by a name.
        let own = !matches!(i.def.krate().name.as_str(), "core" | "alloc" | "std")
            && !matches!(i.ty().kind().rigid(), Some(RigidTy::Closure(..)));
        let share = self.share.filter(|_| own);
        let before = (depth == 1 || share.is_some())
            .then(|| (args.clone(), s.clone(), self.mark(), self.notes.clone(), self.calls));
        let (start, floor) = (left(), share.map(allow));
        let met = self.again.remove(&i);
        let r = self.run(&full, source, args, s);
        self.active.pop();
        let endless = self.again.contains(&i);
        if met {
            self.again.insert(i);
        }
        // The innermost call that used most of the share is the one that is too big.
        let used = start - left();
        let too_big = exhausted() && share.is_some_and(|n| used >= n / 2) && start > used;
        if let Some(floor) = floor {
            restore(floor, if too_big { used } else { 0 })
        }
        if let Some((args, state, loops, notes, calls)) = before {
            if too_big {
                self.back_to(loops);
                (*s, self.notes, self.calls) = (state, notes, calls - 1);
                self.user_depth -= !std as usize;
                self.closed.insert(i, name.clone());
                return Some(self.closed(name, args, types, s));
            }
            if depth == 1 && endless {
                self.back_to(loops);
                (*s, self.notes, self.calls) = (state, notes, calls - 1);
                self.user_depth -= !std as usize;
                self.note(format!("recursion in {name}"));
                return Some(self.closed(name, args, types, s));
            }
        }
        self.user_depth -= !std as usize;
        r
    }
    /// Calls the closure `v` that takes no arguments.
    fn closure(&mut self, v: &V, ty: &Ty, s: &mut State) -> Option<V> {
        let known = match ty.kind().rigid() {
            Some(RigidTy::Closure(d, g)) => {
                Instance::resolve_closure(*d, g, ClosureKind::FnOnce).ok()
            }
            _ => None,
        };
        let Some(i) = known else {
            self.note("call through a function pointer");
            return Some(self.closed("indirect".into(), vec![v.clone()], &[*ty], s));
        };
        self.call(i.def.krate().name, i, vec![v.clone(), unit()], &[*ty, Ty::new_tuple(&[])], s)
    }
    pub(super) fn intrinsic(&mut self, n: &str, args: Vec<V>, types: &[Ty], s: &mut State) -> V {
        match n {
            "cold_path"
            | "assume"
            | "assert_inhabited"
            | "assert_zero_valid"
            | "assert_mem_uninitialized_valid" => unit(),
            "black_box" | "likely" | "unlikely" => args[0].clone(),
            "is_val_statically_known" => boolean(false),
            "ptr_offset_from_unsigned" | "ptr_offset_from" => {
                match (&**bare(&args[0]), &**bare(&args[1])) {
                    (Elem(p, i), Elem(q, j)) if same(p, q) => binary("-", i.clone(), j.clone()),
                    _ => {
                        self.note("distance of unrelated pointers");
                        opaque("distance")
                    }
                }
            }
            "arith_offset" => advance(&args[0], args[1].clone()),
            "write_via_move" => {
                match target(&args[0]) {
                    Some(l) => store(s, &l, args[1].clone()),
                    None => self.note("write through a pointer the lens does not track"),
                }
                unit()
            }
            "read_via_copy" | "volatile_load" => deref(s, &args[0]),
            "saturating_sub" | "saturating_add" => match (as_int(&args[0]), as_int(&args[1])) {
                (Some(a), Some(b)) if n == "saturating_sub" => int((a - b).max(0)),
                _ => self.closed(n.into(), args, types, s),
            },
            // `fabs`, `sqrtf64`, `integer_max`: drop the type from the name.
            "integer_max" | "integer_min"
                if as_int(&args[0]).is_some() && as_int(&args[1]).is_some() =>
            {
                let (a, b) = (as_int(&args[0]).unwrap(), as_int(&args[1]).unwrap());
                int(if n == "integer_max" { a.max(b) } else { a.min(b) })
            }
            _ => {
                let base = n.trim_end_matches("f64").trim_end_matches("f32");
                let base = match base {
                    "fabs" => "abs",
                    "log" => "ln",
                    "integer_max" => "max",
                    "integer_min" => "min",
                    "fma" => "mul_add",
                    b => b,
                };
                self.closed(base.into(), args, types, s)
            }
        }
    }
    /// A call that stays a call. What it may write to becomes its output.
    pub(super) fn closed(&mut self, name: String, args: Vec<V>, types: &[Ty], s: &mut State) -> V {
        let shown: Vec<V> = args
            .iter()
            .map(|v| if target(v).is_some() { deref(s, v) } else { v.clone() })
            .collect();
        for (i, (a, t)) in args.iter().zip(types).enumerate() {
            if !writable(t) {
                continue;
            }
            match target(a) {
                Some(l) => store(s, &l, Rc::new(Call(format!("{name}.out{i}"), shown.clone()))),
                None => self.note(format!("{name} may write through an untracked pointer")),
            }
        }
        Rc::new(Call(name, shown))
    }
    pub(super) fn run(
        &mut self,
        full: &str,
        source: Source,
        args: Vec<V>,
        s: &mut State,
    ) -> Option<V> {
        self.frames += 1;
        let id = self.frames;
        let user = self
            .active
            .last()
            .is_some_and(|i| !matches!(i.def.krate().name.as_str(), "core" | "alloc" | "std"));
        let f = Frame::new(id, short(full), user, source);
        let mut state = std::mem::take(s);
        for (i, v) in args.into_iter().enumerate() {
            state.insert((id, i + 1), v);
        }
        self.stack += 1;
        let exits = Self::merge(self.exec(&f, 0, state, &HashSet::new(), false));
        self.stack -= 1;
        let (_, _, mut end) = exits.into_iter().find(|x| x.0 == RETURN)?;
        let result = end.remove(&(id, 0)).unwrap_or_else(unit);
        end.retain(|k, _| k.0 != id);
        *s = end;
        Some(result)
    }
}
