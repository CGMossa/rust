//! The walker: executes MIR on symbolic values, following calls on demand.
//!
//! It assumes no panic and no integer overflow. Whatever it cannot model becomes an
//! `Opaque` value and a note, never a silent guess.
use std::cell::{OnceCell, RefCell};
use std::collections::*;
use std::rc::Rc;

use E::*;
use rustc_public::abi::{FieldsShape, TagEncoding, VariantsShape};
use rustc_public::mir::mono::*;
use rustc_public::mir::*;
use rustc_public::ty::*;
use rustc_public::{CrateDef, CrateDefType};
use rustc_public_bridge::IndexedVal;

use crate::Opts;
use crate::expr::*;

type State = HashMap<(usize, usize), V>;
/// Where control ends up, under which condition, in which state.
type Exits = Vec<(usize, V, State)>;
const RETURN: usize = usize::MAX;
/// Loops with at most this many constant iterations are unrolled.
const UNROLL: usize = 9;
/// Kept as names: their insides are bit manipulation, not the user's calculation.
const LEAVES: &[&str] = &[
    "floor", "ceil", "round", "trunc", "sqrt", "abs", "exp", "exp_m1", "ln", "ln_1p", "log10",
    "log2", "powi", "powf", "mul_add", "sin", "cos", "tan", "asin", "acos", "atan", "atan2",
    "sinh", "cosh", "tanh", "asinh", "acosh", "atanh", "hypot", "copysign", "cbrt", "to_isize",
    "to_i64",
];

pub struct Calc {
    pub params: Vec<String>,
    pub result: V,
    pub outs: Vec<(String, V)>,
    pub loops: Vec<LoopRec>,
    pub calls: usize,
    pub notes: BTreeMap<String, usize>,
}

pub fn calculation(inst: Instance, opts: &Opts) -> Option<Calc> {
    let body = inst.body()?;
    let mut w = Walker {
        opts,
        frames: 0,
        ids: 0,
        loops: vec![],
        notes: Default::default(),
        calls: 0,
        stack: 0,
        user_depth: 0,
        failed_unrolls: Default::default(),
        params: vec![],
        path: vec![],
    };
    let (mut params, mut args, mut state, mut outs) = (vec![], vec![], State::new(), vec![]);
    for (i, d) in body.arg_locals().iter().enumerate() {
        let name = body
            .var_debug_info
            .iter()
            .find(|v| v.argument_index == Some(i as u16 + 1))
            .map(|v| v.name.clone())
            .unwrap_or(format!("arg{i}"));
        let sym = whole(Rc::new(Sym(name.clone())), &pointee(&d.ty).unwrap_or(d.ty));
        // Memory behind a reference argument is tracked in frame 0, so writes to it are seen.
        if let Some(RigidTy::Ref(_, _, m)) = d.ty.kind().rigid() {
            state.insert((0, i), sym);
            args.push(Rc::new(Ptr(Loc { key: (0, i), path: vec![] })) as V);
            if *m == Mutability::Mut {
                outs.push((name.clone(), i))
            }
        } else {
            args.push(sym)
        }
        params.push(name);
    }
    w.params = params.clone();
    let result = w.run(&inst.name(), body, args, &mut state)?;
    let outs = outs.into_iter().map(|(n, i)| (n, state[&(0, i)].clone())).collect();
    Some(Calc { params, result, outs, loops: w.loops, calls: w.calls, notes: w.notes })
}

struct Frame {
    id: usize,
    body: Rc<Body>,
    names: HashMap<usize, String>,
    func: String,
    cfg: Cfg,
    active: RefCell<HashSet<usize>>,
}
impl Frame {
    /// The locals that occur in any block reachable from `b`.
    fn mentioned_from(&self, b: usize) -> HashSet<usize> {
        struct Locals(HashSet<usize>);
        impl MirVisitor for Locals {
            fn visit_local(&mut self, l: &Local, _: visit::PlaceContext, _: visit::Location) {
                self.0.insert(*l);
            }
        }
        let (mut locals, mut seen, mut todo) =
            (Locals(HashSet::from([0])), HashSet::new(), vec![b]);
        while let Some(b) = todo.pop() {
            if b == RETURN || !seen.insert(b) {
                continue;
            }
            let block = &self.body.blocks[b];
            locals.visit_basic_block(block);
            todo.extend(block.terminator.successors());
        }
        locals.0
    }
    fn at(&self, s: &rustc_public::ty::Span) -> String {
        let f = s.get_filename();
        format!("{} {}:{}", self.func, f.rsplit('/').next().unwrap_or(""), s.get_lines().start_line)
    }
}

/// Control flow without the paths that cannot return.
struct Cfg {
    returns: HashSet<usize>,
    ipdom: HashMap<usize, usize>,
    loops: HashMap<usize, HashSet<usize>>,
}
impl Cfg {
    fn new(b: &Body) -> Cfg {
        let n = b.blocks.len();
        let succ: Vec<Vec<usize>> = b
            .blocks
            .iter()
            .map(|x| match &x.terminator.kind {
                TerminatorKind::Goto { target }
                | TerminatorKind::Drop { target, .. }
                | TerminatorKind::Assert { target, .. } => vec![*target],
                TerminatorKind::SwitchInt { targets, .. } => targets.all_targets(),
                TerminatorKind::Call { target, .. } => target.iter().copied().collect(),
                TerminatorKind::Return => vec![RETURN],
                _ => vec![],
            })
            .collect();
        let mut returns = HashSet::from([RETURN]);
        loop {
            let before = returns.len();
            for i in 0..n {
                if succ[i].iter().any(|s| returns.contains(s)) {
                    returns.insert(i);
                }
            }
            if before == returns.len() {
                break;
            }
        }
        let nodes: Vec<usize> = (0..n).filter(|i| returns.contains(i)).collect();
        let mut pd: HashMap<usize, BTreeSet<usize>> =
            nodes.iter().map(|i| (*i, returns.iter().copied().collect())).collect();
        pd.insert(RETURN, BTreeSet::from([RETURN]));
        loop {
            let mut changed = false;
            for &i in nodes.iter().rev() {
                let mut a = succ[i]
                    .iter()
                    .filter(|s| returns.contains(s))
                    .map(|s| pd[s].clone())
                    .reduce(|a, b| &a & &b)
                    .unwrap();
                a.insert(i);
                if a != pd[&i] {
                    pd.insert(i, a);
                    changed = true
                }
            }
            if !changed {
                break;
            }
        }
        let ipdom = nodes
            .iter()
            .filter_map(|i| {
                pd[i].iter().filter(|j| *j != i).max_by_key(|j| pd[j].len()).map(|j| (*i, *j))
            })
            .collect();
        // Back edges by depth-first search, then the natural loop of each.
        let (mut state, mut stack, mut back) =
            (HashMap::from([(0usize, true)]), vec![(0usize, 0usize)], vec![]);
        while let Some((u, i)) = stack.pop() {
            let Some(&v) = succ[u].get(i) else {
                state.insert(u, false);
                continue;
            };
            stack.push((u, i + 1));
            match state.get(&v) {
                _ if v == RETURN => {}
                None => {
                    state.insert(v, true);
                    stack.push((v, 0))
                }
                Some(true) => back.push((u, v)),
                Some(false) => {}
            }
        }
        let mut loops: HashMap<usize, HashSet<usize>> = HashMap::new();
        for (u, head) in back {
            let l = loops.entry(head).or_default();
            l.insert(head);
            let mut todo = vec![u];
            while let Some(x) = todo.pop() {
                if l.insert(x) {
                    todo.extend((0..n).filter(|p| succ[*p].contains(&x)))
                }
            }
        }
        Cfg { returns, ipdom, loops }
    }
}

fn load(s: &State, l: &Loc) -> V {
    let base = s.get(&l.key).cloned().unwrap_or_else(|| opaque("uninit"));
    l.path.iter().fold(base, |v, p| project(&v, p))
}
/// The memory a pointer value points to, if the walker tracks it.
fn target(v: &V) -> Option<Loc> {
    match &**bare(v) {
        Ptr(l) => Some(l.clone()),
        Elem(p, i) => target(p).map(|mut l| {
            l.path.push(Proj::Index(i.clone()));
            l
        }),
        _ => None,
    }
}
fn deref(s: &State, v: &V) -> V {
    if let Some(l) = target(v) {
        return load(s, &l);
    }
    match &**bare(v) {
        AddrOf(x) => x.clone(),
        Never => Rc::new(Never),
        Elem(p, i) => project(&deref(s, p), &Proj::Index(i.clone())),
        Ite(c, a, b) => ite(c, deref(s, a), deref(s, b)),
        _ => Rc::new(Deref(v.clone())),
    }
}
/// Pointers to elements are always `Elem(array pointer, index)`.
fn pointer(mut l: Loc) -> V {
    if let Some(Proj::Index(i)) = l.path.last() {
        let i = i.clone();
        l.path.pop();
        return Rc::new(Elem(pointer(l), i));
    }
    Rc::new(Ptr(l))
}
fn is_array(t: &Ty) -> bool {
    matches!(t.kind().rigid(), Some(RigidTy::Array(..) | RigidTy::Slice(_)))
}
fn pointee(t: &Ty) -> Option<Ty> {
    match t.kind().rigid() {
        Some(RigidTy::Ref(_, t, _) | RigidTy::RawPtr(t, _)) => Some(*t),
        _ => None,
    }
}
fn writable(t: &Ty) -> bool {
    matches!(
        t.kind().rigid(),
        Some(RigidTy::Ref(_, _, Mutability::Mut) | RigidTy::RawPtr(_, Mutability::Mut))
    )
}
fn scalar(t: &Ty) -> Scalar {
    let int =
        |signed, bytes: usize| Scalar::Int { signed, bits: bytes as u32 * 8, name: t.to_string() };
    match t.kind().rigid() {
        Some(RigidTy::Float(FloatTy::F64)) => Scalar::F64,
        Some(RigidTy::Float(FloatTy::F32)) => Scalar::F32,
        Some(RigidTy::Int(k)) => int(true, k.num_bytes()),
        Some(RigidTy::Uint(k)) => int(false, k.num_bytes()),
        _ => Scalar::Other(t.to_string()),
    }
}
/// `bits` read as a value of integer type `t`.
fn sign(t: &Ty, bits: u128) -> i128 {
    match scalar(t) {
        Scalar::Int { signed: true, bits: n, .. } if n < 128 && bits >> (n - 1) & 1 == 1 => {
            bits as i128 - (1i128 << n)
        }
        _ => bits as i128,
    }
}
/// An input of type `t`. Small arrays are given element by element, because their length is known.
fn whole(v: V, t: &Ty) -> V {
    match t.kind().rigid() {
        Some(RigidTy::Array(e, n)) if n.eval_target_usize().is_ok_and(|n| n <= 16) => Rc::new(Agg(
            "[]".into(),
            0,
            0,
            (0..n.eval_target_usize().unwrap())
                .map(|i| whole(Rc::new(Index(v.clone(), int(i as i128))), e))
                .collect(),
        )),
        _ => v,
    }
}
/// The path from a wrapper such as `MaybeUninit<T>` down to the `T` with the same bytes.
/// For pointers (`NonNull<T>`) any pointer will do; the last item is the type found.
fn unwrap_path(from: &Ty, to: &Ty) -> Option<(Vec<Proj>, Ty)> {
    let (mut t, mut path) = (*from, vec![]);
    for _ in 0..8 {
        if let Some(RigidTy::Pat(base, _)) = t.kind().rigid() {
            t = *base
        }
        if t == *to || (pointee(&t).is_some() && pointee(to).is_some()) {
            return Some((path, t));
        }
        let Some(RigidTy::Adt(d, g)) = t.kind().rigid().cloned() else { return None };
        let v = d.variants().into_iter().next()?;
        let fields: Vec<(usize, FieldDef)> = v
            .fields()
            .into_iter()
            .enumerate()
            .filter(|(_, f)| f.ty_with_args(&g).layout().is_ok_and(|l| l.shape().size.bytes() > 0))
            .collect();
        if matches!(d.kind(), AdtKind::Enum) || fields.len() != 1 {
            return None;
        }
        path.push(Proj::Field(fields[0].0, fields[0].1.name.clone()));
        t = fields[0].1.ty_with_args(&g);
    }
    None
}
/// The constant of type `ty` stored at byte `at` of `a`.
fn decode(ty: &Ty, a: &Allocation, at: usize) -> Option<V> {
    let shape = ty.layout().ok()?.shape();
    let (size, kind) = (shape.size.bytes(), ty.kind());
    let read = |at: usize, n: usize| a.read_partial_uint(at..at + n).ok();
    let part = |tys: Vec<Ty>, offsets: &[usize]| {
        tys.iter().zip(offsets).map(|(t, o)| decode(t, a, at + o)).collect::<Option<Vec<V>>>()
    };
    let offsets = |f: &FieldsShape| match f {
        FieldsShape::Arbitrary { offsets } => offsets.iter().map(|o| o.bytes()).collect(),
        _ => vec![0],
    };
    Some(match kind.rigid()? {
        _ if size == 0 => unit(),
        RigidTy::Float(FloatTy::F64) => {
            Rc::new(E::Num(Lit::F64(f64::from_bits(read(at, 8)? as u64))))
        }
        RigidTy::Float(FloatTy::F32) => {
            Rc::new(E::Num(Lit::F32(f32::from_bits(read(at, 4)? as u32))))
        }
        RigidTy::Bool => boolean(read(at, 1)? != 0),
        RigidTy::Uint(_) | RigidTy::Int(_) => int(sign(ty, read(at, size)?)),
        RigidTy::Tuple(t) => {
            Rc::new(Agg("(,)".into(), 0, 0, part(t.clone(), &offsets(&shape.fields))?))
        }
        RigidTy::Array(t, n) => {
            let (n, each) =
                (n.eval_target_usize().ok()? as usize, t.layout().ok()?.shape().size.bytes());
            if n > 64 {
                return None;
            }
            Rc::new(Agg(
                "[]".into(),
                0,
                0,
                (0..n).map(|i| decode(t, a, at + i * each)).collect::<Option<_>>()?,
            ))
        }
        RigidTy::Adt(d, g) => {
            let (index, offsets) = match &shape.variants {
                VariantsShape::Single { index } => (index.to_index(), offsets(&shape.fields)),
                VariantsShape::Multiple { tag, tag_encoding, tag_field, variants } => {
                    let (rustc_public::abi::Scalar::Initialized { value, .. }
                    | rustc_public::abi::Scalar::Union { value }) = tag;
                    let width = value.size(&rustc_public::target::MachineInfo::target()).bytes();
                    let raw = read(at + offsets(&shape.fields)[*tag_field], width)?;
                    let mask = if width >= 16 { u128::MAX } else { (1 << (width * 8)) - 1 };
                    let index = match tag_encoding {
                        TagEncoding::Direct => d
                            .variants_iter()
                            .position(|v| d.discriminant_for_variant(v.idx()).val & mask == raw)?,
                        TagEncoding::Niche { untagged_variant, niche_variants, niche_start } => {
                            let i = raw.wrapping_sub(*niche_start) & mask;
                            let (lo, hi) = (
                                niche_variants.start().to_index() as u128,
                                niche_variants.end().to_index() as u128,
                            );
                            if i <= hi - lo {
                                (lo + i) as usize
                            } else {
                                untagged_variant.to_index()
                            }
                        }
                    };
                    (index, variants[index].offsets.iter().map(|o| o.bytes()).collect())
                }
                VariantsShape::Empty => return None,
            };
            let v = d.variants().into_iter().nth(index)?;
            let x = d.discriminant_for_variant(v.idx());
            let tag = if matches!(d.kind(), AdtKind::Enum) { sign(&x.ty, x.val) } else { 0 };
            Rc::new(Agg(
                v.name(),
                index,
                tag,
                part(v.fields().iter().map(|f| f.ty_with_args(g)).collect(), &offsets)?,
            ))
        }
        _ => return None,
    })
}
fn wrap(v: V, path: &[Proj]) -> V {
    path.iter().rev().fold(v, |v, p| replace(None, std::slice::from_ref(p), v))
}

fn short(name: &str) -> String {
    let (mut out, mut depth, mut prev) = (String::new(), 0, ' ');
    for c in name.chars() {
        match c {
            '<' => depth += 1,
            '>' if prev != '-' => depth -= 1,
            c if depth == 0 => out.push(c),
            _ => {}
        }
        prev = c
    }
    let p: Vec<&str> = out.split("::").filter(|s| !s.is_empty()).collect();
    match p.as_slice() {
        [.., f, c] if c.starts_with('{') => format!("{f} closure"),
        [.., f] => f.to_string(),
        [] => name.to_string(),
    }
}

struct Walker<'a> {
    opts: &'a Opts,
    frames: usize,
    ids: usize,
    loops: Vec<LoopRec>,
    notes: BTreeMap<String, usize>,
    calls: usize,
    stack: usize,
    user_depth: usize,
    failed_unrolls: HashMap<(String, usize), usize>,
    params: Vec<String>,
    /* conditions known to hold here */ path: Vec<V>,
}
/// A place is either tracked memory or part of a plain value.
enum Spot {
    Mem(Loc),
    Val(V),
}

impl Walker<'_> {
    fn note(&mut self, s: impl Into<String>) {
        *self.notes.entry(s.into()).or_default() += 1
    }

    // ---- places and operands
    fn spot(&mut self, f: &Frame, s: &State, p: &Place) -> Spot {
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
    fn read(&mut self, f: &Frame, s: &State, p: &Place) -> V {
        match self.spot(f, s, p) {
            Spot::Mem(l) => load(s, &l),
            Spot::Val(v) => v,
        }
    }
    fn write(&mut self, f: &Frame, s: &mut State, p: &Place, v: V, span: &rustc_public::ty::Span) {
        let computed = matches!(&*v, Bin(..) | Neg(_) | Call(..) | Ite(..) | Cast(..))
            || matches!(&*v, Index(_, i) if as_int(i).is_none());
        let v = match f.names.get(&p.local) {
            Some(n) if p.projection.is_empty() && computed => {
                self.ids += 1;
                Rc::new(Let(Rc::new(Bind {
                    id: self.ids,
                    name: n.clone(),
                    at: f.at(span),
                    val: v,
                })))
            }
            _ => v,
        };
        match self.spot(f, s, p) {
            Spot::Mem(l) => store(s, &l, v),
            Spot::Val(_) => self.note("write through a pointer the lens does not track"),
        }
    }
    fn operand(&mut self, f: &Frame, s: &State, o: &Operand) -> V {
        match o {
            Operand::Copy(p) | Operand::Move(p) => self.read(f, s, p),
            Operand::Constant(c) => self.constant(&c.const_),
            Operand::RuntimeChecks(_) => boolean(false),
        }
    }
    fn constant(&mut self, c: &MirConst) -> V {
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
    fn rvalue(&mut self, f: &Frame, s: &State, r: &Rvalue) -> V {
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
                    UnOp::Neg => Rc::new(Neg(a)),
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
    fn binop(&mut self, o: &BinOp, a: V, b: V) -> V {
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
    fn cast(&mut self, kind: &CastKind, v: V, from: &Ty, to: &Ty) -> V {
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
    fn pointer_cast(&mut self, v: V, from: &Ty, to: &Ty) -> V {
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
    fn same_kind(&mut self, v: V, from: &Ty, to: &Ty) -> V {
        match (pointee(from), pointee(to)) {
            (Some(a), Some(b)) => self.pointer_cast(v, &a, &b),
            _ => v,
        }
    }
    /// Same bytes, other type.
    fn convert(&mut self, v: V, from: &Ty, to: &Ty) -> V {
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

    // ---- control flow
    fn merge(exits: Exits) -> Exits {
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
    fn resume(&mut self, f: &Frame, exits: Exits, stops: &HashSet<usize>) -> Exits {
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
    fn exec(
        &mut self,
        f: &Frame,
        mut b: usize,
        mut s: State,
        stops: &HashSet<usize>,
        mut inside: bool,
    ) -> Exits {
        loop {
            if !std::mem::take(&mut inside) {
                if b == RETURN || stops.contains(&b) {
                    return vec![(b, boolean(true), s)];
                }
                if !f.cfg.returns.contains(&b) {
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
                TerminatorKind::Goto { target }
                | TerminatorKind::Drop { target, .. }
                | TerminatorKind::Assert { target, .. } => b = *target,
                TerminatorKind::Return => b = RETURN,
                TerminatorKind::Call { func, args, destination, target, .. } => {
                    let Some(target) = target else { return vec![] };
                    let types: Vec<Ty> =
                        args.iter().map(|o| o.ty(body.locals()).unwrap()).collect();
                    let args: Vec<V> = args.iter().map(|o| self.operand(f, &s, o)).collect();
                    let result = match func.ty(body.locals()).unwrap().kind().rigid() {
                        Some(RigidTy::FnDef(d, g)) => match Instance::resolve(*d, g) {
                            Ok(i) => self.call(d, i, args, &types, &mut s),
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
                        let c = is(&v, &ty, x);
                        rest = and(rest, not(c.clone()));
                        arms.push((c, t))
                    }
                    arms.push((rest, targets.otherwise()));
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
    fn run_loop(&mut self, f: &Frame, h: usize, start: State, stops: &HashSet<usize>) -> Exits {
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
    fn unroll(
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
        let (loops, notes, calls) = (self.loops.len(), self.notes.clone(), self.calls);
        let (mut s, mut path, mut left) = (start.clone(), boolean(true), vec![]);
        for _ in 0..UNROLL {
            let mut again = None;
            for (b, c, s1) in Self::merge(self.exec(f, h, s.clone(), until, true)) {
                if b == h {
                    again = Some((c, s1))
                } else {
                    left.push((b, and(path.clone(), c), s1))
                }
            }
            let Some((c, s1)) = again else { return Some(Self::merge(left)) };
            path = and(path, c);
            s = s1;
        }
        *self.failed_unrolls.entry(key).or_default() += 1;
        self.loops.truncate(loops);
        self.notes = notes;
        self.calls = calls;
        None
    }
    /// Replaces everything the loop changes by loop variables and runs the body once.
    fn summarise(&mut self, f: &Frame, h: usize, start: State, until: &HashSet<usize>) -> Exits {
        let id = self.loops.len();
        self.loops.push(LoopRec {
            at: f.at(&f.body.blocks[h].terminator.source_info.span),
            names: vec![],
            vars: vec![],
            cond: boolean(true),
        });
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
            self.loops.truncate(id + 1);
            changed.retain(|l| !more.iter().any(|m| covers(m, l)));
            changed.extend(more);
            changed.sort_by_key(|l| (l.key, format!("{:?}", l.path)));
        }
    }

    /// A loop that tests the *new* values at its bottom, and is known to pass that test on entry,
    /// is a plain `while`. Returns its condition and restates the exit in terms of the final values.
    fn rotate(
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

    // ---- calls
    fn call(
        &mut self,
        def: &FnDef,
        i: Instance,
        mut args: Vec<V>,
        types: &[Ty],
        s: &mut State,
    ) -> Option<V> {
        let (full, krate) = (i.name(), def.krate().name);
        let name = short(&full);
        if i.is_empty_shim() {
            return Some(unit());
        }
        let std = matches!(krate.as_str(), "core" | "alloc" | "std");
        if let Some(n) = i.intrinsic_name() {
            return Some(self.intrinsic(&n, args, types, s));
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
        if self.stack > 200 {
            self.note(format!("recursion in {name}"));
            return Some(self.closed(name, args, types, s));
        }
        let body = if matches!(i.kind, InstanceKind::Virtual { .. }) { None } else { i.body() };
        let Some(body) = body else {
            self.note(format!("no source for {name}"));
            return Some(self.closed(name, args, types, s));
        };
        // Closures are called with their arguments packed in a tuple.
        let want = body.arg_locals().len();
        let packed = matches!(i.ty().kind().rigid(), Some(RigidTy::Closure(..)))
            && args.len() == 2
            && want == 2
            && types[1] != body.arg_locals()[1].ty;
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
        let r = self.run(&full, body, args, s);
        self.user_depth -= !std as usize;
        r
    }
    fn intrinsic(&mut self, n: &str, args: Vec<V>, types: &[Ty], s: &mut State) -> V {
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
    fn closed(&mut self, name: String, args: Vec<V>, types: &[Ty], s: &mut State) -> V {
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
    fn run(&mut self, full: &str, body: Body, args: Vec<V>, s: &mut State) -> Option<V> {
        self.frames += 1;
        let id = self.frames;
        let mut names = HashMap::new();
        for d in &body.var_debug_info {
            if let VarDebugInfoContents::Place(p) = &d.value {
                if p.projection.is_empty() {
                    names.entry(p.local).or_insert(d.name.clone());
                }
            }
        }
        let f = Frame {
            id,
            cfg: Cfg::new(&body),
            body: Rc::new(body),
            names,
            func: short(full),
            active: Default::default(),
        };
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

/// `v` with the loop variables `vals` at their values on entry.
fn at_entry(v: &V, vals: &[V], init: &[V]) -> V {
    rewrite(
        v,
        &|v| vals.iter().position(|x| same(x, v)).map(|i| init[i].clone()),
        &mut HashMap::new(),
    )
}
fn store(s: &mut State, l: &Loc, v: V) {
    let new = replace(s.get(&l.key), &l.path, v);
    s.insert(l.key, new);
}
fn advance(p: &V, by: V) -> V {
    match &**bare(p) {
        Elem(q, i) => Rc::new(Elem(q.clone(), binary("+", i.clone(), by))),
        _ if as_int(&by) == Some(0) => p.clone(),
        _ => Rc::new(Elem(p.clone(), by)),
    }
}
fn covers(a: &Loc, b: &Loc) -> bool {
    a.key == b.key
        && a.path.len() <= b.path.len()
        && a.path
            .iter()
            .zip(&b.path)
            .all(|p| matches!(p, (Proj::Field(i, _), Proj::Field(j, _)) if i == j))
}
/// The smallest parts in which two versions of one variable differ.
fn difference(a: &V, b: &V, at: &mut Loc, out: &mut Vec<Loc>) {
    if same(a, b) {
        return;
    }
    if let (Elem(p, _), Elem(q, _)) = (&**bare(a), &**bare(b)) {
        if same(p, q) {
            let mut l = at.clone();
            l.path.push(Proj::Field(POSITION, String::new()));
            out.push(l);
            return;
        }
    }
    if let (Agg(m, i, _, x), Agg(n, j, _, y)) = (&**peel(a), &**peel(b)) {
        if m == n && m != "[]" && i == j && x.len() == y.len() {
            for (k, (x, y)) in x.iter().zip(y).enumerate() {
                at.path.push(Proj::Field(k, k.to_string()));
                difference(x, y, at, out);
                at.path.pop();
            }
            return;
        }
    }
    out.push(at.clone());
}
fn discriminant(v: &V, names: &Rc<Vec<(i128, String)>>) -> V {
    match &**peel(v) {
        Agg(_, _, d, _) => int(*d),
        Ite(c, a, b) => ite(c, discriminant(a, names), discriminant(b, names)),
        Never => Rc::new(Never),
        _ => Rc::new(Discr(v.clone(), names.clone())),
    }
}
/// The condition under which `v`, of type `t`, equals the switch value `x`.
fn is(v: &V, t: &Ty, x: u128) -> V {
    if matches!(t.kind().rigid(), Some(RigidTy::Bool)) {
        return if x == 0 { not(peel_bool(v)) } else { peel_bool(v) };
    }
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
fn peel_bool(v: &V) -> V {
    if as_bool(v).is_some() { peel(v).clone() } else { v.clone() }
}
