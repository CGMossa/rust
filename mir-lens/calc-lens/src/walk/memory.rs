//! Tracked memory: what pointers mean, reading and writing parts of values.
use super::*;

pub(super) fn load(s: &State, l: &Loc) -> V {
    let base = s.get(&l.key).cloned().unwrap_or_else(|| opaque("uninit"));
    l.path.iter().fold(base, |v, p| project(&v, p))
}
/// The memory a pointer value points to, if the walker tracks it.
pub(super) fn target(v: &V) -> Option<Loc> {
    match &**bare(v) {
        Ptr(l) => Some(l.clone()),
        Elem(p, i) => target(p).map(|mut l| {
            l.path.push(Proj::Index(i.clone()));
            l
        }),
        _ => None,
    }
}
pub(super) fn deref(s: &State, v: &V) -> V {
    if !spend() {
        return opaque("gave up");
    }
    if let Some(l) = target(v) {
        return load(s, &l);
    }
    opened(v);
    match &**bare(v) {
        AddrOf(x) => x.clone(),
        Never => Rc::new(Never),
        Elem(p, i) => project(&deref(s, p), &Proj::Index(i.clone())),
        Ite(c, a, b) => ite(c, deref(s, a), deref(s, b)),
        _ => Rc::new(Deref(v.clone())),
    }
}
/// Pointers to elements are always `Elem(array pointer, index)`.
pub(super) fn pointer(mut l: Loc) -> V {
    if let Some(Proj::Index(i)) = l.path.last() {
        let i = i.clone();
        l.path.pop();
        return Rc::new(Elem(pointer(l), i));
    }
    Rc::new(Ptr(l))
}
pub(super) fn store(s: &mut State, l: &Loc, v: V) {
    let new = replace(s.get(&l.key), &l.path, v);
    s.insert(l.key, new);
}
pub(super) fn advance(p: &V, by: V) -> V {
    match &**bare(p) {
        Elem(q, i) => Rc::new(Elem(q.clone(), binary("+", i.clone(), by))),
        _ if as_int(&by) == Some(0) => p.clone(),
        _ => Rc::new(Elem(p.clone(), by)),
    }
}
pub(super) fn covers(a: &Loc, b: &Loc) -> bool {
    a.key == b.key
        && a.path.len() <= b.path.len()
        && a.path
            .iter()
            .zip(&b.path)
            .all(|p| matches!(p, (Proj::Field(i, _), Proj::Field(j, _)) if i == j))
}
/// The smallest parts in which two versions of one variable differ.
pub(super) fn difference(a: &V, b: &V, at: &mut Loc, out: &mut Vec<Loc>) {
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
