//! The walker: executes MIR on symbolic values, following calls on demand.
//!
//! It follows the paths that return, and records what must hold for them (`checks`). Whatever it cannot model becomes an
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

mod calls;
mod cfg;
mod checks;
mod flow;
mod memory;
mod types;
mod values;
use cfg::*;
use memory::*;
pub use types::qualified;
use types::*;
use values::*;

type State = HashMap<(usize, usize), V>;
/// Where control ends up, under which condition, in which state.
type Exits = Vec<(usize, V, State)>;
const RETURN: usize = usize::MAX;
/// Loops with at most this many constant iterations are unrolled.
const UNROLL: usize = 9;
/// Steps after which a round of a loop is too costly to try a few more on the off chance.
const COSTLY: usize = 100_000;
/// Steps for one call when a function does not fit as a whole. What needs more is kept closed.
const SHARES: [usize; 2] = [500_000, 100_000];
/// Kept as names: their insides are bit manipulation, not the user's calculation.
const LEAVES: &[&str] = &[
    "floor", "ceil", "round", "trunc", "sqrt", "abs", "exp", "exp_m1", "ln", "ln_1p", "log10",
    "log2", "powi", "powf", "mul_add", "sin", "cos", "tan", "asin", "acos", "atan", "atan2",
    "sinh", "cosh", "tanh", "asinh", "acosh", "atanh", "hypot", "copysign", "cbrt", "to_isize",
    "to_i64",
];

pub struct Calc {
    pub params: Vec<String>,
    pub shapes: Vec<Shape>,
    pub result: V,
    pub outs: Vec<(String, V)>,
    pub loops: Vec<LoopRec>,
    pub calls: usize,
    pub notes: BTreeMap<String, usize>,
    /// Calls that were too big to open.
    pub kept: BTreeSet<String>,
    pub checks: Vec<Check>,
    /// Integer operations that would stop the program if they overflowed.
    pub overflows: Vec<V>,
    /// The loop variables that the result depends on: loop, position.
    pub needed: HashSet<(usize, usize)>,
    /// Every named value the user's code computes, in order.
    pub named: Vec<Rc<Bind>>,
}

/// The calculation of `inst`, or why there is none.
pub fn calculation(inst: Instance, opts: &Opts) -> Result<Calc, &'static str> {
    let (mut calc, mut gave_up) = (None, true);
    for share in [None].into_iter().chain(SHARES.map(Some)) {
        refill();
        forget_names();
        calc = walk(inst, opts, share);
        gave_up = exhausted();
        if !gave_up {
            break;
        }
    }
    refill();
    if gave_up {
        return Err(
            "gave up: too many calls and branches; keep some closed with --stop NAME or --depth N, or wrap it with fixed sizes",
        );
    }
    calc.ok_or("never returns")
}
/// Whether it takes or gives a float, directly or in an array or struct.
pub fn is_numeric(inst: Instance) -> bool {
    let Some(body) = inst.body() else { return false };
    body.arg_locals()
        .iter()
        .chain([body.ret_local()])
        .any(|d| shape(&pointee(&d.ty).unwrap_or(d.ty)).has_float())
}
fn walk(inst: Instance, opts: &Opts, share: Option<usize>) -> Option<Calc> {
    let body = inst.body()?;
    let types: Vec<Ty> = body.arg_locals().iter().map(|d| pointee(&d.ty).unwrap_or(d.ty)).collect();
    let shapes = types.iter().map(shape);
    let mut w = Walker {
        opts,
        share,
        closed: HashMap::new(),
        frames: 0,
        ids: 0,
        loops: vec![],
        notes: Default::default(),
        calls: 0,
        stack: 0,
        user_depth: 0,
        failed_unrolls: Default::default(),
        params: vec![],
        active: vec![inst],
        again: HashSet::new(),
        sources: HashMap::new(),
        path: vec![],
        checks: vec![],
        overflows: vec![],
        named: vec![],
        site: String::new(),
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
    let result = w.run(&inst.name(), Source::new(body), args, &mut state)?;
    let outs: Vec<(String, V)> =
        outs.into_iter().map(|(n, i)| (n, state[&(0, i)].clone())).collect();
    let shapes = shapes.collect();
    let mut reached = Reached::default();
    reached.add(&w.loops, outs.iter().map(|(_, v)| v).chain([&result]).cloned().collect());
    Some(Calc {
        params,
        shapes,
        result,
        outs,
        loops: w.loops,
        calls: w.calls,
        notes: w.notes,
        kept: w.closed.into_values().collect(),
        checks: w.checks,
        overflows: w.overflows,
        needed: reached.vars,
        named: w.named,
    })
}
struct Walker<'a> {
    opts: &'a Opts,
    /// steps that one call may use
    share: Option<usize>,
    /// functions that needed more, with their names
    closed: HashMap<Instance, String>,
    frames: usize,
    ids: usize,
    loops: Vec<LoopRec>,
    notes: BTreeMap<String, usize>,
    calls: usize,
    stack: usize,
    user_depth: usize,
    failed_unrolls: HashMap<(String, usize), usize>,
    params: Vec<String>,
    /// functions being walked right now
    active: Vec<Instance>,
    /// functions found to call themselves again and again
    again: HashSet<Instance>,
    sources: HashMap<Instance, Option<Source>>,
    /// conditions known to hold here
    path: Vec<V>,
    checks: Vec<Check>,
    overflows: Vec<V>,
    named: Vec<Rc<Bind>>,
    /// the last place in the user's code that called something
    site: String,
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
}
