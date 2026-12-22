//! calc-lens: print the composed calculation behind a function's result.
//!
//! `calc-lens [options] <crate>` runs cargo with itself as the rustc wrapper, like clippy does.
//! In the wrapper it walks calls symbolically through `rustc_public`; see README.md.
#![feature(rustc_private)]
extern crate rustc_driver;
extern crate rustc_interface;
extern crate rustc_middle;
#[macro_use]
extern crate rustc_public;
extern crate rustc_public_bridge;

mod error;
mod eval;
mod expr;
mod hazard;
mod print;
mod walk;

use std::ops::ControlFlow;
use std::process::{Command, exit};

use rustc_public::mir::mono::Instance;
use rustc_public::ty::*;

const USAGE: &str = "usage: calc-lens [options] [crate directory]
  --fn NAME       only functions whose name contains NAME (repeatable)
  --depth N       open calls at most N levels deep; std is always opened
  --expand NAME   open calls to NAME even below --depth (repeatable)
  --stop NAME     keep calls to NAME closed (repeatable)
  --example NAME  look at a library-type example instead of the library
  --with T=TYPE   open generic functions with this type, or N=3 for a constant (repeatable)
  --fold          hide lines that only compute indices; the names stay listed
  --check FILE    evaluate the formulas on recorded cases and compare (not the printed text)
  --error         measure rounding error against high-precision arithmetic, on made-up
                  inputs or on those of --check
  --range X=A..B  inputs for argument X, or for its length with len(X)=A..B (repeatable)
  --samples N     how many inputs to make up (default 200)";

#[derive(Default, Clone, Debug)]
pub struct Opts {
    pub fns: Vec<String>,
    pub depth: Option<usize>,
    pub expand: Vec<String>,
    pub stop: Vec<String>,
    pub check: Option<String>,
    pub with: Vec<(String, String)>,
    pub fold: bool,
    pub error: bool,
    pub ranges: Vec<(String, f64, f64)>,
    pub samples: usize,
}
fn bad(what: String) -> ! {
    eprintln!("{what}\n{USAGE}");
    exit(2)
}

fn parse(args: impl Iterator<Item = String>) -> (Opts, Option<String>, String) {
    let (mut o, mut example, mut dir, mut args) =
        (Opts { samples: 200, ..Opts::default() }, None, ".".to_string(), args);
    while let Some(a) = args.next() {
        let mut val = || {
            args.next().unwrap_or_else(|| {
                eprintln!("{a} needs a value\n{USAGE}");
                exit(2)
            })
        };
        match a.as_str() {
            "--fn" => o.fns.push(val()),
            "--depth" => {
                o.depth = Some(val().parse().unwrap_or_else(|_| {
                    eprintln!("--depth needs a number");
                    exit(2)
                }))
            }
            "--expand" => o.expand.push(val()),
            "--stop" => o.stop.push(val()),
            "--check" => {
                o.check = Some(
                    std::fs::canonicalize(val())
                        .unwrap_or_else(|e| {
                            eprintln!("--check: {e}");
                            exit(2)
                        })
                        .display()
                        .to_string(),
                )
            }
            "--fold" => o.fold = true,
            "--error" => o.error = true,
            "--samples" => {
                o.samples = val().parse().unwrap_or_else(|_| bad("--samples needs a number".into()))
            }
            "--with" => {
                let v = val();
                let Some((n, t)) = v.split_once('=') else {
                    bad(format!("--with {v}: expected T=f64"))
                };
                o.with.push((n.into(), t.into()))
            }
            "--range" => {
                let v = val();
                let range = v.split_once('=').and_then(|(n, r)| {
                    let (a, b) = r.split_once("..")?;
                    Some((n.to_string(), a.parse().ok()?, b.parse().ok()?))
                });
                match range {
                    Some(r) if r.1 <= r.2 => o.ranges.push(r),
                    _ => bad(format!("--range {v}: expected x=1e-3..10")),
                }
            }
            "--example" => example = Some(val()),
            "-h" | "--help" => {
                println!("{USAGE}");
                exit(0)
            }
            x if x.starts_with('-') => {
                eprintln!("unknown option {x}\n{USAGE}");
                exit(2)
            }
            _ => dir = a,
        }
    }
    (o, example, dir)
}

const OPTS: &str = "CALC_LENS_OPTS";

fn main() {
    if let Ok(opts) = std::env::var(OPTS) {
        wrapper(parse(opts.split('\u{1f}').filter(|s| !s.is_empty()).map(String::from)).0)
    } else {
        front_end()
    }
}

fn front_end() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let (opts, example, dir) = parse(raw.into_iter());
    let mut flat: Vec<String> = vec![];
    for (k, vs) in [("--fn", &opts.fns), ("--expand", &opts.expand), ("--stop", &opts.stop)] {
        for v in vs {
            flat.extend([k.to_string(), v.clone()])
        }
    }
    if let Some(d) = opts.depth {
        flat.extend(["--depth".into(), d.to_string()])
    }
    for (n, t) in &opts.with {
        flat.extend(["--with".into(), format!("{n}={t}")])
    }
    for (n, a, b) in &opts.ranges {
        flat.extend(["--range".into(), format!("{n}={a:e}..{b:e}")])
    }
    flat.extend(["--samples".into(), opts.samples.to_string()]);
    for (on, k) in [(opts.fold, "--fold"), (opts.error, "--error")] {
        if on {
            flat.push(k.into())
        }
    }
    if let Some(c) = &opts.check {
        flat.extend(["--check".into(), c.clone()])
    }
    // An own target directory: the flags below would otherwise invalidate the user's builds.
    let target =
        std::env::var("CARGO_TARGET_DIR").unwrap_or_else(|_| "target".into()) + "/calc-lens";
    let nonce =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let mut c = Command::new("cargo");
    if !env!("CALC_LENS_TOOLCHAIN").is_empty() {
        c.env("RUSTUP_TOOLCHAIN", env!("CALC_LENS_TOOLCHAIN"));
    }
    c.current_dir(&dir).args(["rustc", "--quiet"]);
    match &example {
        Some(e) => c.args(["--example", e]),
        None => c.arg("--lib"),
    };
    // The nonce makes cargo run the wrapper again although no source changed.
    c.args(["--", "--cfg", &format!("calc_lens_run=\"{nonce}\"")])
        .env("CARGO_TARGET_DIR", target)
        .env("RUSTC_WRAPPER", "")
        .env("RUSTC_WORKSPACE_WRAPPER", std::env::current_exe().unwrap())
        .env("RUSTFLAGS", "-Zalways-encode-mir -Zinline-mir=no -Zmir-opt-level=1 -Awarnings \
             -Zmir-enable-passes=-SimplifyLocals-before-const-prop,-SimplifyLocals-after-value-numbering,-SimplifyLocals-final")
        .env("RUST_MIN_STACK", "1073741824")
        // rustc aborts when type names were written but no warning followed, unless this is set.
        .env("RUSTC_LOG", std::env::var_os("RUSTC_LOG").unwrap_or("off".into()))
        .env(OPTS, format!("\u{1f}{}", flat.join("\u{1f}")));
    exit(c.status().map(|s| s.code().unwrap_or(1)).unwrap_or_else(|e| {
        eprintln!("cannot run cargo: {e}");
        1
    }))
}

fn wrapper(opts: Opts) {
    let args: Vec<String> = std::env::args().skip(1).collect(); // args[0] is the real rustc
    if !args.iter().any(|a| a.contains("calc_lens_run")) {
        exit(
            Command::new(&args[0])
                .args(&args[1..])
                .status()
                .map(|s| s.code().unwrap_or(1))
                .unwrap_or(1),
        )
    }
    let run = || {
        report(&opts);
        ControlFlow::<(), ()>::Continue(())
    };
    if let Err(rustc_public::CompilerError::Failed) = run!(&args, run) {
        exit(1)
    }
}

/// The function with `--with` filled in, or how it reads with its open parameters.
fn instance(item: rustc_public::CrateItem, name: &str, opts: &Opts) -> Result<Instance, String> {
    if let Ok(i) = Instance::try_from(item) {
        return Ok(i);
    }
    let kind = item.ty().kind();
    let Some(RigidTy::FnDef(def, args)) = kind.rigid() else { return Err(name.into()) };
    let (mut open, mut full) = (vec![], vec![]);
    let given = |n: &str| opts.with.iter().find(|w| w.0 == n).map(|w| w.1.as_str());
    for a in &args.0 {
        full.push(match a {
            GenericArgKind::Lifetime(_) => {
                GenericArgKind::Lifetime(Region { kind: RegionKind::ReErased })
            }
            GenericArgKind::Type(t) => {
                let TyKind::Param(p) = t.kind() else { return Err(name.into()) };
                match given(&p.name).and_then(plain_type) {
                    Some(t) => GenericArgKind::Type(t),
                    None => {
                        open.push(p.name.clone());
                        continue;
                    }
                }
            }
            GenericArgKind::Const(c) => {
                let TyConstKind::Param(p) = c.kind() else { return Err(name.into()) };
                match given(&p.name).and_then(|n| n.parse().ok()) {
                    Some(n) => GenericArgKind::Const(
                        TyConst::try_from_target_usize(n).map_err(|_| name.to_string())?,
                    ),
                    None => {
                        open.push(p.name.clone());
                        continue;
                    }
                }
            }
        })
    }
    if open.is_empty() {
        Instance::resolve(*def, &GenericArgs(full)).map_err(|_| name.into())
    } else {
        Err(format!("{name}<{}>", open.join(", ")))
    }
}
fn plain_type(n: &str) -> Option<Ty> {
    Some(match n {
        "f64" => Ty::from_rigid_kind(RigidTy::Float(FloatTy::F64)),
        "f32" => Ty::from_rigid_kind(RigidTy::Float(FloatTy::F32)),
        "usize" => Ty::usize_ty(),
        "u32" => Ty::unsigned_ty(UintTy::U32),
        "u64" => Ty::unsigned_ty(UintTy::U64),
        "i32" => Ty::signed_ty(IntTy::I32),
        "i64" => Ty::signed_ty(IntTy::I64),
        "isize" => Ty::signed_ty(IntTy::Isize),
        "bool" => Ty::bool_ty(),
        _ => return None,
    })
}

fn report(opts: &Opts) {
    let (mut generic, mut other) = (vec![], 0);
    let cases = opts.check.as_ref().map(|f| eval::read_cases(f));
    for item in rustc_public::all_local_items() {
        use rustc_public::CrateDef;
        let name = item.trimmed_name().rsplit("::").next().unwrap().to_string();
        let wanted = if cases.is_some() || opts.fns.is_empty() {
            true
        } else {
            opts.fns.iter().any(|f| name.contains(f.as_str()))
        };
        if !wanted || !matches!(item.kind(), rustc_public::ItemKind::Fn) || name.starts_with('{') {
            continue;
        }
        if cases.as_ref().is_some_and(|c| !c.contains_key(&name)) {
            continue;
        }
        let inst = match instance(item, &name, opts) {
            Ok(i) => i,
            Err(n) => {
                generic.push(n);
                continue;
            }
        };
        let name = if cases.is_some() { name } else { walk::qualified(&inst.name()) };
        if opts.fns.is_empty() && !walk::is_numeric(inst) {
            other += 1;
            continue;
        }
        let calc = match walk::calculation(inst, opts) {
            Ok(c) => c,
            Err(why) => {
                println!("\nfn {name}()\n  {why}");
                continue;
            }
        };
        match &cases {
            Some(c) if !opts.error => eval::check(&name, &calc, &c[&name]),
            c => {
                let inputs = c.as_ref().map(|c| error::inputs(&c[&name]));
                let m = opts.error.then(|| error::measure(&calc, opts, inputs));
                print::show(&name, &calc, opts.fold, m.as_ref())
            }
        }
    }
    if other > 0 {
        println!("\n{other} functions without floats skipped; name them with --fn to see them")
    }
    if !generic.is_empty() {
        println!(
            "\ngeneric, skipped: {} (give types with --with, e.g. --with T=f64)",
            generic.join(", ")
        )
    }
}
