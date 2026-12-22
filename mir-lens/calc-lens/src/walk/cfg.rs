//! One function being walked: its control flow and its names.
use super::*;

/// What is known about a function before it is walked. Reading it from the compiler is slow.
#[derive(Clone)]
pub(super) struct Source {
    pub(super) body: Rc<Body>,
    names: Rc<HashMap<usize, String>>,
    cfg: Rc<Cfg>,
}
impl Source {
    pub(super) fn new(body: Body) -> Source {
        let mut names = HashMap::new();
        for d in &body.var_debug_info {
            if let VarDebugInfoContents::Place(p) = &d.value {
                if p.projection.is_empty() {
                    names.entry(p.local).or_insert(d.name.clone());
                }
            }
        }
        Source { cfg: Rc::new(Cfg::new(&body)), names: Rc::new(names), body: Rc::new(body) }
    }
}

pub(super) struct Frame {
    pub(super) id: usize,
    pub(super) body: Rc<Body>,
    pub(super) names: Rc<HashMap<usize, String>>,
    pub(super) func: String,
    /// Not part of the standard library.
    pub(super) user: bool,
    pub(super) cfg: Rc<Cfg>,
    pub(super) active: RefCell<HashSet<usize>>,
}
impl Frame {
    pub(super) fn new(id: usize, func: String, user: bool, s: Source) -> Frame {
        let active = Default::default();
        Frame { id, body: s.body, names: s.names, func, user, cfg: s.cfg, active }
    }
    /// The locals that occur in any block reachable from `b`.
    pub(super) fn mentioned_from(&self, b: usize) -> HashSet<usize> {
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
    pub(super) fn at(&self, s: &rustc_public::ty::Span) -> String {
        let f = s.get_filename();
        format!("{} {}:{}", self.func, f.rsplit('/').next().unwrap_or(""), s.get_lines().start_line)
    }
}

/// Control flow without the paths that cannot return.
pub(super) struct Cfg {
    pub(super) returns: HashSet<usize>,
    pub(super) ipdom: HashMap<usize, usize>,
    pub(super) loops: HashMap<usize, HashSet<usize>>,
}
impl Cfg {
    pub(super) fn new(b: &Body) -> Cfg {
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
