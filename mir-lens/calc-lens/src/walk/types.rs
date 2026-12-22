//! From compiler types and constants to the values of the expression graph.
use rustc_public::mir::alloc::{AllocId, GlobalAlloc};

use super::*;

pub(super) fn shape(t: &Ty) -> Shape {
    match (t.kind().rigid(), scalar(t)) {
        (Some(RigidTy::Bool), _) => Shape::Bool,
        (Some(RigidTy::Array(e, n)), _) => {
            Shape::Array(Box::new(shape(e)), n.eval_target_usize().ok().map(|n| n as usize))
        }
        (Some(RigidTy::Slice(e)), _) => Shape::Array(Box::new(shape(e)), None),
        (_, Scalar::F64) => Shape::F64,
        (_, Scalar::F32) => Shape::F32,
        (_, Scalar::Int { signed, .. }) => Shape::Int(signed),
        (Some(RigidTy::Adt(d, g)), _) if matches!(d.kind(), AdtKind::Struct) => {
            let fields = d.variants()[0].fields();
            let fields: Vec<(String, Shape)> =
                fields.iter().map(|f| (f.name.clone(), shape(&f.ty_with_args(g)))).collect();
            // A pointer inside a struct is not followed: private invariants are the rule there.
            if fields.iter().any(|f| matches!(f.1, Shape::Other(_))) {
                Shape::Other(t.to_string())
            } else {
                Shape::Struct(fields)
            }
        }
        _ => Shape::Other(t.to_string()),
    }
}
pub(super) fn is_array(t: &Ty) -> bool {
    matches!(t.kind().rigid(), Some(RigidTy::Array(..) | RigidTy::Slice(_)))
}
pub(super) fn pointee(t: &Ty) -> Option<Ty> {
    match t.kind().rigid() {
        Some(RigidTy::Ref(_, t, _) | RigidTy::RawPtr(t, _)) => Some(*t),
        _ => None,
    }
}
pub(super) fn writable(t: &Ty) -> bool {
    matches!(
        t.kind().rigid(),
        Some(RigidTy::Ref(_, _, Mutability::Mut) | RigidTy::RawPtr(_, Mutability::Mut))
    )
}
pub(super) fn scalar(t: &Ty) -> Scalar {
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
pub(super) fn sign(t: &Ty, bits: u128) -> i128 {
    match scalar(t) {
        Scalar::Int { signed: true, bits: n, .. } if n < 128 && bits >> (n - 1) & 1 == 1 => {
            bits as i128 - (1i128 << n)
        }
        _ => bits as i128,
    }
}
/// An input of type `t`. Small arrays are given element by element, because their length is known.
pub(super) fn whole(v: V, t: &Ty) -> V {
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
pub(super) fn unwrap_path(from: &Ty, to: &Ty) -> Option<(Vec<Proj>, Ty)> {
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
fn memory(id: AllocId) -> Option<Allocation> {
    match GlobalAlloc::from(id) {
        GlobalAlloc::Memory(a) => Some(a),
        GlobalAlloc::Static(s) => s.eval_initializer().ok(),
        _ => None,
    }
}
fn elements(t: &Ty, a: &Allocation, at: usize, n: usize) -> Option<V> {
    let each = t.layout().ok()?.shape().size.bytes();
    if n > 1024 {
        return None;
    }
    let x = (0..n).map(|i| decode(t, a, at + i * each)).collect::<Option<_>>()?;
    Some(Rc::new(Agg("[]".into(), 0, 0, x)))
}
/// The constant of type `ty` stored at byte `at` of `a`.
pub(super) fn decode(ty: &Ty, a: &Allocation, at: usize) -> Option<V> {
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
        RigidTy::Ref(_, t, _) if size == 8 => {
            let id = a.provenance.ptrs.iter().find(|p| p.0 == at)?.1.0;
            Rc::new(AddrOf(decode(t, &memory(id)?, read(at, size)? as usize)?))
        }
        RigidTy::Ref(_, t, _) if size == 16 => {
            let id = a.provenance.ptrs.iter().find(|p| p.0 == at)?.1.0;
            let (to, start, n) = (memory(id)?, read(at, 8)? as usize, read(at + 8, 8)? as usize);
            if matches!(t.kind().rigid(), Some(RigidTy::Str)) {
                let bytes =
                    (start..start + n).map(|i| Some(to.read_partial_uint(i..i + 1).ok()? as u8));
                let text = String::from_utf8(bytes.collect::<Option<_>>()?).ok()?;
                return Some(Rc::new(E::Text(format!("{text:?}"))));
            }
            let Some(RigidTy::Slice(t)) = t.kind().rigid().cloned() else { return None };
            Rc::new(AddrOf(elements(&t, &to, start, n)?))
        }
        RigidTy::Uint(_) | RigidTy::Int(_) => int(sign(ty, read(at, size)?)),
        RigidTy::Tuple(t) => {
            Rc::new(Agg("(,)".into(), 0, 0, part(t.clone(), &offsets(&shape.fields))?))
        }
        RigidTy::Array(t, n) => elements(t, a, at, n.eval_target_usize().ok()? as usize)?,
        // What is inside can change while the program runs.
        RigidTy::Adt(d, _) if d.trimmed_name().ends_with("UnsafeCell") => return None,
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
            let tag = if matches!(d.kind(), AdtKind::Enum) {
                let x = d.discriminant_for_variant(v.idx());
                sign(&x.ty, x.val)
            } else {
                0
            };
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
pub(super) fn wrap(v: V, path: &[Proj]) -> V {
    path.iter().rev().fold(v, |v, p| replace(None, std::slice::from_ref(p), v))
}

/// `Type::method` for methods, the plain name for functions.
pub fn qualified(full: &str) -> String {
    let name = short(full);
    let owner = match full.strip_prefix('<') {
        // `<path::Type<G> as Trait>::method`, or `<path::Type<G>>::method`
        Some(rest) => {
            let (mut depth, mut end) = (0, rest.len());
            for (i, c) in rest.char_indices() {
                match c {
                    '<' => depth += 1,
                    '>' if depth == 0 => {
                        end = i;
                        break;
                    }
                    '>' => depth -= 1,
                    ' ' if depth == 0 && rest[i..].starts_with(" as ") => {
                        end = i;
                        break;
                    }
                    _ => {}
                }
            }
            short(&rest[..end])
        }
        None => short(full.rsplit_once("::").map_or("", |x| x.0)),
    };
    if owner.starts_with(char::is_uppercase) { format!("{owner}::{name}") } else { name }
}
pub(super) fn short(name: &str) -> String {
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
