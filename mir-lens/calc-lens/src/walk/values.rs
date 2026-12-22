//! Places, operands and rvalues.
use super::*;

impl Walker<'_> {
    pub(super) fn spot(&mut self, f: &Frame, s: &State, p: &Place) -> Spot {
        let mut r = Spot::Mem(Loc { key: (f.id, p.local), path: vec![] });
        for (n, e) in p.projection.iter().enumerate() {
            let step = match e {
                ProjectionElem::Deref => {
                    let v = match &r {
                        Spot::Mem(l) => load(s, l),
                        Spot::Val(v) => v.clone(),
                    };
                    r = match target(&v) {
                        Some(l) => Spot::Mem(l),
                        None => Spot::Val(deref(s, &v)),
                    };
                    continue;
                }
                ProjectionElem::Field(i, _) => {
                    let base = Place {
                        local: p.local,
                        projection: p.projection[..n]
                            .iter()
                            .filter(|e| !matches!(e, ProjectionElem::Downcast(_)))
                            .cloned()
                            .collect(),
                    };
                    let variant = match p.projection[..n].last() {
                        Some(ProjectionElem::Downcast(v)) => v.to_index(),
                        _ => 0,
                    };
                    let name = base.ty(f.body.locals()).ok().and_then(|t| match t.kind().rigid() {
                        Some(RigidTy::Adt(d, _)) => d
                            .variants()
                            .get(variant)
                            .and_then(|v| v.fields().get(*i).map(|f| f.name.clone())),
                        _ => None,
                    });
                    Proj::Field(*i, name.unwrap_or_else(|| i.to_string()))
                }
                ProjectionElem::Downcast(v) => Proj::Variant(v.to_index()),
                ProjectionElem::Index(l) => {
                    Proj::Index(load(s, &Loc { key: (f.id, *l), path: vec![] }))
                }
                ProjectionElem::ConstantIndex { offset, from_end: false, .. } => {
                    Proj::Index(int(*offset as i128))
                }
                ProjectionElem::ConstantIndex { offset, from_end: true, .. } => {
                    let v = match &r {
                        Spot::Mem(l) => load(s, l),
                        Spot::Val(v) => v.clone(),
                    };
                    Proj::Index(binary("-", len(&v), int(*offset as i128)))
                }
                x => {
                    self.note(format!("projection {x:?}"));
                    return Spot::Val(opaque("projection"));
                }
            };
            match &mut r {
                Spot::Mem(l) => l.path.push(step),
                Spot::Val(v) => *v = project(v, &step),
            }
        }
        r
    }
    pub(super) fn read(&mut self, f: &Frame, s: &State, p: &Place) -> V {
        match self.spot(f, s, p) {
            Spot::Mem(l) => load(s, &l),
            Spot::Val(v) => v,
        }
    }
    pub(super) fn write(
        &mut self,
        f: &Frame,
        s: &mut State,
        p: &Place,
        v: V,
        span: &rustc_public::ty::Span,
    ) {
        let computed = matches!(&*v, Bin(..) | Neg(_) | Call(..) | Ite(..) | Cast(..))
            || matches!(&*v, Index(_, i) if as_int(i).is_none());
        let v = match f.names.get(&p.local) {
            Some(n) if p.projection.is_empty() && computed => {
                self.ids += 1;
                let b = Rc::new(Bind { id: self.ids, name: n.clone(), at: f.at(span), val: v });
                if f.user {
                    self.named.push(b.clone())
                }
                Rc::new(Let(b))
            }
            _ => v,
        };
        match self.spot(f, s, p) {
            Spot::Mem(l) => store(s, &l, v),
            Spot::Val(_) => self.note("write through a pointer the lens does not track"),
        }
    }
    pub(super) fn operand(&mut self, f: &Frame, s: &State, o: &Operand) -> V {
        match o {
            Operand::Copy(p) | Operand::Move(p) => self.read(f, s, p),
            Operand::Constant(c) => self.constant(&c.const_),
            Operand::RuntimeChecks(_) => boolean(false),
        }
    }
    pub(super) fn constant(&mut self, c: &MirConst) -> V {
        let ty = c.ty();
        let a = match c.kind() {
            ConstantKind::Allocated(a) => a,
            ConstantKind::ZeroSized => return unit(),
            _ => {
                self.note("generic constant");
                return opaque("const");
            }
        };
        decode(&ty, a, 0).unwrap_or_else(|| Rc::new(Text(format!("const {ty}"))))
    }

    // ---- rvalues
    pub(super) fn rvalue(&mut self, f: &Frame, s: &State, r: &Rvalue) -> V {
        match r {
            Rvalue::Use(o, _) => self.operand(f, s, o),
            Rvalue::CopyForDeref(p) => self.read(f, s, p),
            Rvalue::Ref(_, _, p) | Rvalue::AddressOf(_, p) | Rvalue::Reborrow(_, _, p) => {
                match self.spot(f, s, p) {
                    Spot::Mem(l) => pointer(l),
                    Spot::Val(v) => match &*v {
                        Deref(x) => x.clone(),
                        Index(a, i) => Rc::new(Elem(Rc::new(AddrOf(a.clone())), i.clone())),
                        _ => Rc::new(AddrOf(v)),
                    },
                }
            }
            Rvalue::BinaryOp(o, a, b) => {
                let (a, b) = (self.operand(f, s, a), self.operand(f, s, b));
                self.binop(o, a, b)
            }
            Rvalue::CheckedBinaryOp(o, a, b) => {
                let (a, b) = (self.operand(f, s, a), self.operand(f, s, b));
                Rc::new(Agg("(,)".into(), 0, 0, vec![self.binop(o, a, b), boolean(false)]))
            }
            Rvalue::UnaryOp(o, a) => {
                let a = self.operand(f, s, a);
                match o {
                    UnOp::Not => not(a),
                    UnOp::Neg => match &**peel(&a) {
                        Neg(b) => {
                            // The name of the inner value goes, but it was used.
                            if let Let(b) = &*a {
                                rename(b)
                            }
                            b.clone()
                        }
                        _ => Rc::new(Neg(a)),
                    },
                    UnOp::PtrMetadata => len(&deref(s, &a)),
                }
            }
            Rvalue::Len(p) => len(&self.read(f, s, p)),
            Rvalue::Discriminant(p) => {
                let ty = p.ty(f.body.locals()).unwrap();
                let names = match ty.kind().rigid() {
                    Some(RigidTy::Adt(d, _)) if matches!(d.kind(), AdtKind::Enum) => d
                        .variants_iter()
                        .map(|v| {
                            let x = d.discriminant_for_variant(v.idx());
                            (sign(&x.ty, x.val), v.name())
                        })
                        .collect(),
                    _ => vec![],
                };
                discriminant(&self.read(f, s, p), &Rc::new(names))
            }
            Rvalue::Aggregate(k, ops) => {
                let mut v: Vec<V> = ops.iter().map(|o| self.operand(f, s, o)).collect();
                match k {
                    AggregateKind::Adt(d, variant, _, _, active) => {
                        if let Some(field) = active {
                            let x = v.pop().unwrap();
                            v = (0..*field).map(|_| opaque("uninit")).collect();
                            v.push(x)
                        }
                        let name = d.variant(*variant).map(|v| v.name()).unwrap_or_default();
                        let tag = if matches!(d.kind(), AdtKind::Enum) {
                            let x = d.discriminant_for_variant(*variant);
                            sign(&x.ty, x.val)
                        } else {
                            0
                        };
                        Rc::new(Agg(name, variant.to_index(), tag, v))
                    }
                    AggregateKind::Array(_) => Rc::new(Agg("[]".into(), 0, 0, v)),
                    AggregateKind::RawPtr(..) => v.swap_remove(0), // the length lives in the array itself
                    _ => Rc::new(Agg("(,)".into(), 0, 0, v)),
                }
            }
            Rvalue::Cast(kind, o, to) => {
                let (v, from) = (self.operand(f, s, o), o.ty(f.body.locals()).unwrap());
                self.cast(kind, v, &from, to)
            }
            Rvalue::Repeat(o, n) => {
                let v = self.operand(f, s, o);
                match n.eval_target_usize() {
                    Ok(n) if n <= 64 => Rc::new(Agg("[]".into(), 0, 0, vec![v; n as usize])),
                    Ok(n) => Rc::new(Call("repeat".into(), vec![v, int(n as i128)])),
                    _ => opaque("array"),
                }
            }
            Rvalue::ThreadLocalRef(_) => {
                self.note("thread local");
                opaque("thread local")
            }
        }
    }
    pub(super) fn binop(&mut self, o: &BinOp, a: V, b: V) -> V {
        use BinOp::*;
        binary(
            match o {
                Add | AddUnchecked => "+",
                Sub | SubUnchecked => "-",
                Mul | MulUnchecked => "*",
                Div => "/",
                Rem => "%",
                BitXor => "^",
                BitAnd => "&",
                BitOr => "|",
                Shl | ShlUnchecked => "<<",
                Shr | ShrUnchecked => ">>",
                Eq => "==",
                Lt => "<",
                Le => "<=",
                Ne => "!=",
                Ge => ">=",
                Gt => ">",
                Offset => return advance(&a, b),
                Cmp => {
                    self.note("three-way comparison");
                    return opaque("cmp");
                }
            },
            a,
            b,
        )
    }
    pub(super) fn cast(&mut self, kind: &CastKind, v: V, from: &Ty, to: &Ty) -> V {
        use CastKind::*;
        if from == to {
            return v;
        }
        match kind {
            IntToFloat | FloatToInt | FloatToFloat | IntToInt => match (as_int(&v), scalar(to)) {
                (Some(i), Scalar::Int { bits, .. })
                    if i >= 0 && (bits > 64 || i < 1 << (bits - 1)) =>
                {
                    int(i)
                }
                (_, t) => Rc::new(Cast(t, v)),
            },
            _ => match (pointee(from), pointee(to)) {
                (Some(a), Some(b)) => self.pointer_cast(v, &a, &b),
                _ if matches!(kind, Transmute | Subtype | BoxDerefTransmute) => {
                    self.convert(v, from, to)
                }
                _ => v,
            },
        }
    }
    pub(super) fn pointer_cast(&mut self, v: V, from: &Ty, to: &Ty) -> V {
        if from == to {
            return v;
        }
        if is_array(from) && !is_array(to) {
            return Rc::new(Elem(v, int(0)));
        }
        if !is_array(from) && is_array(to) {
            if let Elem(p, i) = &**bare(&v) {
                if as_int(i) == Some(0) {
                    return p.clone();
                }
            }
        }
        if let (Some((path, found)), Some(mut l)) = (unwrap_path(from, to), target(&v)) {
            if found == *to || pointee(to).is_some() {
                l.path.extend(path);
                return pointer(l);
            }
        }
        v
    }
    pub(super) fn same_kind(&mut self, v: V, from: &Ty, to: &Ty) -> V {
        match (pointee(from), pointee(to)) {
            (Some(a), Some(b)) => self.pointer_cast(v, &a, &b),
            _ => v,
        }
    }
    /// Same bytes, other type.
    pub(super) fn convert(&mut self, v: V, from: &Ty, to: &Ty) -> V {
        if from == to {
            return v;
        }
        if let (Some(RigidTy::Array(a, _)), Some(RigidTy::Array(b, _))) =
            (from.kind().rigid(), to.kind().rigid())
        {
            if let Agg(n, i, d, x) = &**peel(&v) {
                return Rc::new(Agg(
                    n.clone(),
                    *i,
                    *d,
                    x.iter().map(|x| self.convert(x.clone(), a, b)).collect(),
                ));
            }
        }
        if let Some((path, found)) = unwrap_path(from, to) {
            let v = path.iter().fold(v, |v, p| project(&v, p));
            return self.same_kind(v, &found, to);
        }
        if let Some((path, found)) = unwrap_path(to, from) {
            let v = self.same_kind(v, from, &found);
            return wrap(v, &path);
        }
        match (scalar(from), scalar(to)) {
            (Scalar::Other(_), _) | (_, Scalar::Other(_)) => {
                self.note(format!("transmute {from} to {to}"));
                opaque("transmute")
            }
            (_, t) => Rc::new(Bits(t, v)),
        }
    }
}

pub(super) fn discriminant(v: &V, names: &Rc<Vec<(i128, String)>>) -> V {
    if !spend() {
        return opaque("gave up");
    }
    opened(v);
    match &**peel(v) {
        Agg(_, _, d, _) => int(*d),
        Ite(c, a, b) => ite(c, discriminant(a, names), discriminant(b, names)),
        Never => Rc::new(Never),
        _ => Rc::new(Discr(v.clone(), names.clone())),
    }
}
/// The condition under which `v`, of type `t`, equals the switch value `x`.
pub(super) fn is(v: &V, t: &Ty, x: u128) -> V {
    if !spend() {
        return opaque("gave up");
    }
    if matches!(t.kind().rigid(), Some(RigidTy::Bool)) {
        return if x == 0 { not(peel_bool(v)) } else { peel_bool(v) };
    }
    opened(v);
    match &**peel(v) {
        Ite(c, a, b) => {
            let (a, b) = (is(a, t, x), is(b, t, x));
            if as_bool(&a).is_some() || as_bool(&b).is_some() {
                ite(c, a, b)
            } else {
                or(and(c.clone(), a), and(not(c.clone()), b))
            }
        }
        Never => boolean(false),
        _ => binary("==", v.clone(), int(sign(t, x))),
    }
}
pub(super) fn peel_bool(v: &V) -> V {
    if as_bool(v).is_some() { peel(v).clone() } else { v.clone() }
}
