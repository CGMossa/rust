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

mod eval;
mod expr;
mod hazard;
mod print;
mod walk;

use std::ops::ControlFlow;
use std::process::{Command, exit};

const USAGE: &str = "usage: calc-lens [options] [crate directory]
  --fn NAME       only functions whose name contains NAME (repeatable)
  --depth N       open calls at most N levels deep; std is always opened
  --expand NAME   open calls to NAME even below --depth (repeatable)
  --stop NAME     keep calls to NAME closed (repeatable)
  --example NAME  look at a library-type example instead of the library
  --check FILE    evaluate the printed formulas on recorded cases and compare";

#[derive(Default, Clone, Debug)]
pub struct Opts {
    pub fns: Vec<String>,
    pub depth: Option<usize>,
    pub expand: Vec<String>,
    pub stop: Vec<String>,
    pub check: Option<String>,
}

fn parse(args: impl Iterator<Item = String>) -> (Opts, Option<String>, String) {
    let (mut o, mut example, mut dir, mut args) = (Opts::default(), None, ".".to_string(), args);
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
        .env("RUSTFLAGS", "-Zalways-encode-mir -Zinline-mir=no -Zmir-opt-level=1 -Awarnings")
        .env("RUST_MIN_STACK", "1073741824")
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

fn report(opts: &Opts) {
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
        let Ok(inst) = rustc_public::mir::mono::Instance::try_from(item) else { continue };
        let Some(calc) = walk::calculation(inst, opts) else {
            println!("\nfn {name}()\n  never returns");
            continue;
        };
        match &cases {
            Some(c) => eval::check(&name, &calc, &c[&name]),
            None => print::show(&name, &calc),
        }
    }
}
