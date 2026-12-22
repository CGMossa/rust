//! End-to-end tests: run the built `calc-lens` on `tests/fixtures`.
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}
fn target() -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fixtures")
}
fn lens(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_calc-lens"))
        .args(args)
        .arg(fixtures())
        .env("CARGO_TARGET_DIR", target())
        .output()
        .unwrap();
    assert!(out.status.success(), "calc-lens failed:\n{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}
fn all() -> &'static str {
    static O: OnceLock<String> = OnceLock::new();
    O.get_or_init(|| lens(&[]))
}
/// The section the lens printed for one function.
fn section<'a>(text: &'a str, name: &str) -> &'a str {
    let head = format!("fn {name}(");
    text.split("\n\n")
        .find(|s| s.trim_start().starts_with(&head))
        .unwrap_or_else(|| panic!("no section for {name} in:\n{text}"))
}
fn body_lines(s: &str) -> usize {
    s.lines().filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with(['!', '-'])).count()
        - 1
}
#[track_caller]
fn has(s: &str, needle: &str) {
    assert!(s.contains(needle), "missing {needle:?} in:\n{s}")
}
#[track_caller]
fn lacks(s: &str, needle: &str) {
    assert!(!s.contains(needle), "unexpected {needle:?} in:\n{s}")
}

#[test]
fn every_formula_reproduces_the_real_function_bit_for_bit() {
    let run = Command::new("cargo")
        .args(["run", "-q", "--release", "--example", "cases"])
        .current_dir(fixtures())
        .env("CARGO_TARGET_DIR", target().join("cases"))
        .env("RUSTC_WRAPPER", "")
        .output()
        .unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let file = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("cases.txt");
    std::fs::write(&file, &run.stdout).unwrap();
    let report = lens(&["--check", file.to_str().unwrap()]);
    for name in [
        "update",
        "sqrt_newton",
        "newton_capped",
        "bisect",
        "std_dev",
        "dot",
        "horner",
        "sum_f32",
        "cumsum",
        "rescaled_sum",
        "trace_of_product",
        "pair_energy",
        "linear1d",
        "multilinear2d",
        "asinh_2019",
        "asinh_2020",
        "asinh_2022",
    ] {
        has(&report, &format!("{name}: 200/200 bit-identical"));
    }
}
#[test]
fn composition_across_functions_is_one_expression() {
    let s = section(all(), "update");
    has(s, "RESULT = (x + (delta / scale)) * scale");
    has(s, "!! divided by `scale`, then multiplied back");
}
#[test]
fn a_loop_is_a_recurrence_and_its_criterion_is_flagged() {
    let s = section(all(), "sqrt_newton");
    has(s, "while abs((x@L1 * x@L1) - c) > (1e-9 * c)");
    has(s, "x ← 0.5 * (x@L1 + (c / x@L1))");
    has(s, "!! stopping test");
}
#[test]
fn values_are_followed_through_structs_and_results() {
    let s = section(all(), "linear1d");
    has(s, "x1 = x0 + step");
    has(s, "slope = (y1 - y0) / (x1 - x0)");
    has(s, "!! `step` was just added to `x0`, then `x0` is subtracted");
    assert!(body_lines(s) <= 14, "{} lines:\n{s}", body_lines(s));
}
#[test]
fn constant_loops_over_arrays_unroll_completely() {
    let s = section(all(), "multilinear2d");
    for bad in ["⟨", "loop L", "store("] {
        lacks(s, bad)
    }
    assert!(body_lines(s) <= 40, "{} lines:\n{s}", body_lines(s));
}
#[test]
fn writes_through_mutable_references_are_results() {
    has(section(all(), "cumsum"), "*out = ")
}
#[test]
fn historical_asinh_bugs_are_flagged_and_the_fix_is_not() {
    has(section(all(), "asinh_2019"), "!! `x + sqrt(x*x + c)` cancels when `x` is negative");
    lacks(section(all(), "asinh_2020"), "cancels when");
    has(section(all(), "asinh_2020"), "!! `ln` of a sum loses digits when the sum is near 1");
    lacks(section(all(), "asinh_2022"), "!!");
}
#[test]
fn depth_zero_shows_only_the_outermost_calls() {
    let s = lens(&["--fn", "std_dev", "--depth", "0"]);
    has(&s, "RESULT = sqrt(variance(xs))");
}
#[test]
fn expand_opens_one_call_and_leaves_the_rest_closed() {
    let s = lens(&["--fn", "std_dev", "--depth", "0", "--expand", "variance"]);
    has(&s, "mean(xs)");
    has(&s, "loop L1");
    lacks(&s, "loop L2");
}
#[test]
fn a_closed_call_that_writes_through_a_reference_is_not_ignored() {
    let s = lens(&["--fn", "rescaled_sum", "--stop", "rescale"]);
    has(&s, "rescale");
    lacks(&s, "RESULT = (a + b) + c");
}

#[test]
fn a_loop_tested_at_the_bottom_is_shown_once_as_a_while() {
    let out = lens(&["--fn", "std_dev"]);
    for want in [
        "while i@L1 != len(xs)",
        "m = acc@L1 / (len(xs) as f64)",
        "RESULT = sqrt(acc@L2 / ((len(xs) - 1) as f64))",
    ] {
        has(&out, want)
    }
}

/// `--check` proves the expressions, not their names, so the names need a test of their own.
#[test]
fn a_printed_name_means_one_thing() {
    for s in all().split("\n\n").filter(|s| s.trim_start().starts_with("fn ")) {
        let head = s.trim_start().lines().next().unwrap();
        let params = &head[head.find('(').unwrap() + 1..head.len() - 1];
        let mut seen: Vec<&str> = params.split(", ").collect();
        for l in s.lines().filter(|l| !l.contains("loop L")) {
            let Some((name, _)) = l.trim().split_once(" = ") else { continue };
            if name.contains([' ', '*']) || name == "RESULT" {
                continue;
            }
            assert!(!seen.contains(&name), "{name:?} has two meanings in:\n{s}");
            seen.push(name);
        }
    }
}
