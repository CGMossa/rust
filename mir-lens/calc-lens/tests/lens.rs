//! End-to-end tests: run the built `calc-lens` on `tests/fixtures`.
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Mutex, OnceLock, TryLockError};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}
fn target(n: usize) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("fixtures{n}"))
}
fn lens(args: &[&str]) -> String {
    timed(args).0
}
/// The output, and the seconds it took. Runs that share a target directory wait for each other in
/// cargo, so each of a few directories serves one run at a time, and that wait does not count.
fn timed(args: &[&str]) -> (String, u64) {
    static FREE: [Mutex<()>; 3] = [const { Mutex::new(()) }; 3];
    let (n, _held) = loop {
        let free = FREE.iter().enumerate().find_map(|(n, m)| match m.try_lock() {
            Ok(held) => Some((n, held)),
            Err(TryLockError::Poisoned(e)) => Some((n, e.into_inner())),
            Err(TryLockError::WouldBlock) => None,
        });
        match free {
            Some(x) => break x,
            None => std::thread::sleep(std::time::Duration::from_millis(20)),
        }
    };
    let start = std::time::Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_calc-lens"))
        .args(args)
        .arg(fixtures())
        .env("CARGO_TARGET_DIR", target(n))
        .output()
        .unwrap();
    assert!(out.status.success(), "calc-lens failed:\n{}", String::from_utf8_lossy(&out.stderr));
    (String::from_utf8(out.stdout).unwrap(), start.elapsed().as_secs())
}
fn all() -> &'static str {
    static O: OnceLock<String> = OnceLock::new();
    O.get_or_init(|| lens(&[]))
}
/// The section the lens printed for one function.
fn section<'a>(text: &'a str, name: &str) -> &'a str {
    let (head, method) = (format!("fn {name}("), format!("::{name}("));
    text.split("\n\n")
        .find(|s| s.trim_start().starts_with(&head) || s.lines().next().unwrap().contains(&method))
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
        .env("CARGO_TARGET_DIR", target(0).join("cases"))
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
        "trimmed_mean",
        "must_have_a_root",
        "average_step",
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
        "horner_table",
        "upper_tail",
        "side",
        "acosh_old",
        "acosh_new",
        "to_degrees_old",
        "yeo_johnson_old",
        "yeo_johnson_new",
        "l1_loss_old",
        "cauchy_loss_old",
        "welsch_loss_new",
        "weibull_cdf_old",
        "rayleigh_quantile_new",
        "pmt_old",
        "pmt_new",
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

/// Correct digits of the result: (worst, typical).
fn digits(name: &str, ranges: &[&str]) -> (f64, f64) {
    worst_and_typical(&measured(&[name], ranges))
}
fn measured(names: &[&str], ranges: &[&str]) -> String {
    let mut args = vec!["--error"];
    names.iter().for_each(|n| args.extend(["--fn", n]));
    ranges.iter().for_each(|r| args.extend(["--range", r]));
    lens(&args)
}
fn worst_and_typical(out: &str) -> (f64, f64) {
    let line = out
        .lines()
        .find(|l| l.contains("fewest correct digits found"))
        .unwrap_or_else(|| panic!("no measurement in:\n{out}"));
    let num: Vec<f64> = line
        .split_whitespace()
        .filter_map(|w| w.trim_matches([',', '(', ')']).parse().ok())
        .collect();
    (num[num.len() - 2], num[num.len() - 1])
}
#[test]
fn error_matches_a_loss_worked_out_by_hand() {
    // 1 + 1e-10 is rounded by at most 2^-53, so the difference keeps -log10(2^-53 / 1e-10) = 5.95 digits.
    let (worst, _) = digits("there_and_back", &["x=1e-10..1.0001e-10"]);
    assert!((5.9..6.3).contains(&worst), "{worst}");
}
#[test]
fn error_separates_the_old_asinh_from_the_fixed_one() {
    for (name, range, ok) in [
        ("asinh_2019", "x=-1e9..-1e8", 0.0..1.0),
        ("asinh_2020", "x=1e-9..1e-7", 6.0..9.5),
        ("asinh_2022", "x=1e-9..1e-7", 15.0..17.0),
        ("asinh_2022", "x=-1e9..-1e8", 15.0..17.0),
    ] {
        let (worst, _) = digits(name, &[range]);
        assert!(ok.contains(&worst), "{name} on {range}: {worst}");
    }
}
/// `1 + 1e-200` needs far more than the 256 bits the reference starts with.
#[test]
fn error_reference_is_precise_enough_for_tiny_inputs() {
    assert!(digits("asinh_2020", &["x=1e-200..2e-200"]).0 < 1.0);
    assert!(digits("asinh_2022", &["x=1e-200..2e-200"]).0 > 15.0);
}
#[test]
fn error_sees_overflow_of_an_intermediate_value() {
    assert!(digits("naive_norm", &["x=1e200..2e200", "y=1e200..2e200"]).0 < 1.0);
    assert!(digits("naive_norm", &["x=1..2", "y=1..2"]).0 > 15.0);
    let out = measured(&["naive_norm"], &["x=1e200..2e200", "y=1e200..2e200"]);
    has(&out, "inputs: `x * x`");
}
#[test]
fn error_counts_a_correct_underflow_as_correct() {
    // The true value is below the smallest f64, so 0 is the right answer.
    assert_eq!(digits("tail", &["x=800..900"]).0, 16.0);
}
#[test]
fn error_reports_nan_where_there_is_a_true_value() {
    let out = measured(&["logistic"], &["x=700..900"]);
    has(&out, "gave NaN although the exact result is a number");
}
#[test]
fn error_blames_the_line_and_shows_when_a_pattern_is_harmless() {
    // x0 near 1e6 is rounded by 5.8e-11; relative to the step 0.01 that leaves about 8 digits.
    let s = lens(&[
        "--fn",
        "linear1d",
        "--error",
        "--range",
        "start=1e6..1.001e6",
        "--range",
        "step=0.01..0.0101",
        "--range",
        "x=1e6..1.001e6",
    ]);
    has(&s, "digits: `x1 - x0`");
    has(&s, "fewest at start = ");
    let (worst, _) = digits("update", &["x=1..2", "delta=1..2", "scale=1..2"]);
    assert!(worst > 15.0, "{worst}");
}
#[test]
fn index_arithmetic_is_shown_unless_folded() {
    let args = ["--fn", "multilinear2d"];
    has(&lens(&args), "i'2 = i + (loc + 1)");
    let s = lens(&[&args[..], &["--fold"]].concat());
    lacks(&s, "i'2 = ");
    has(&s, "interped'3 = ");
    has(&s, "hidden by --fold: ");
}
#[test]
fn generic_functions_are_opened_with_given_types_and_never_skipped_silently() {
    has(section(&lens(&["--fn", "lerp", "--with", "T=f64"]), "lerp"), "RESULT = a + ((b - a) * t)");
    has(section(&lens(&["--fn", "sum_of", "--with", "N=3"]), "sum_of"), "x[2]");
    has(all(), "generic, skipped: lerp<T>, sum_of<N>");
}

/// Bugs from published code, on inputs that are ordinary for the formula rather than chosen for the bug.
#[test]
fn error_tells_every_historical_bug_from_its_fix() {
    let small = ["x=1e-12..10", "s=1e-12..10", "lambda=0.1..3", "scale=0.1..10", "p=1e-12..0.999"];
    let more = ["sigma=0.1..10", "rate=1e-6..0.1", "nper=1..360", "pv=1e3..1e6"];
    // One run per set of ranges: a run compiles the fixtures and is what takes the time.
    let runs: &[(&[&str], Vec<&str>)] = &[
        (&["acosh"], vec!["x=1.000000000001..1.01"]),
        (&["to_degrees"], vec!["x=0.001..10"]),
        (
            &["yeo_johnson", "l1_loss", "cauchy_loss", "welsch_loss", "rayleigh_quantile", "pmt"],
            [&small[..], &more].concat(),
        ),
        (
            &["weibull_cdf", "log_softmax"],
            vec![
                "x=1e-6..10",
                "scale=0.1..10",
                "shape=0.5..3",
                "a=10..30",
                "b=-10..10",
                "c=-10..10",
            ],
        ),
    ];
    let mut wrong = vec![];
    for (names, ranges) in runs {
        let versions: Vec<String> =
            names.iter().flat_map(|n| [format!("{n}_old"), format!("{n}_new")]).collect();
        let out = measured(&versions.iter().map(String::as_str).collect::<Vec<_>>(), ranges);
        for name in *names {
            let digits = |v| worst_and_typical(section(&out, &format!("{name}_{v}"))).0;
            let mark =
                |v| if section(all(), &format!("{name}_{v}")).contains("!!") { "!!" } else { "  " };
            let (old, new) = (digits("old"), digits("new"));
            println!("{name:<18} old {old:>4.1} {} new {new:>4.1} {}", mark("old"), mark("new"));
            // A rounded π costs one rounding step in f32, and the fixed `acosh` still loses digits
            // very close to 1. The others lose whole digits before the fix only.
            let enough = match *name {
                "to_degrees" => 0.2,
                "acosh" => 1.0,
                _ => 2.5,
            };
            if new - old < enough {
                wrong.push(*name)
            }
        }
    }
    assert!(wrong.is_empty(), "not told apart: {wrong:?}");
}
#[test]
fn structs_of_numbers_are_measured_too() {
    let s = lens(&["--fn", "log_density", "--error", "--range", "self.sd=0.1..10"]);
    has(&s, "z = (x - self.mean) / self.sd");
    has(&s, "fewest correct digits found");
}
#[test]
fn constants_behind_references_are_read() {
    let s = section(all(), "clamp_unit");
    has(s, "0.25");
    lacks(s, "const &");
}
/// Whatever the input, an answer or an honest refusal has to come in reasonable time.
#[test]
fn work_is_bounded() {
    let (s, seconds) = timed(&["--fn", "rectilinear"]);
    has(&s, "-- kept closed");
    assert!(seconds < 40, "{seconds} s");
}
/// Only the heavy calls stay closed, and they are named. The formula around them is shown.
#[test]
fn a_function_that_is_too_big_is_shown_around_its_heavy_calls() {
    let s = lens(&["--fn", "table_then_scale"]);
    lacks(&s, "gave up");
    has(&s, "* scale) + 1.0");
    has(&s, "interpn(grids, vals, true, x");
    let kept = s.lines().find(|l| l.contains("-- kept closed, or the whole would be too big: "));
    let kept = kept.expect("no line that names them").split_once("big: ").unwrap().1;
    for name in kept.split_once("; see").unwrap().0.split(", ") {
        has(&s, &format!("{name}("));
    }
    // Nothing is kept closed where everything fits.
    lacks(section(all(), "multilinear2d"), "kept closed");
}
/// The branches around a closed call are easy, so a score for them alone would look perfect.
#[test]
fn there_is_no_score_without_the_heavy_calls() {
    let s = lens(&["--fn", "table_or_zero", "--error", "--samples", "20"]);
    lacks(&s, "fewest correct digits found");
    has(&s, "not measured: the result depends on interpn, which is kept closed; try --fn interpn");
}
#[test]
fn made_up_names_leave_the_names_in_the_code_alone() {
    let s = section(all(), "own_t1");
    has(s, "t1 = t2 * t2");
    has(s, "RESULT = ((t1 * t1) + 1.0) / (t1 + 2.0)");
}
#[test]
fn parallel_halves_are_opened() {
    let s = section(all(), "both_halves");
    has(s, "left = a * 2.0");
    has(s, "right = b + 1.0");
    has(s, "RESULT = left - right");
    lacks(s, "NOT MODELLED");
}
#[test]
fn recursion_stays_a_call_unless_its_end_is_known() {
    let s = section(all(), "reflected");
    // For x < 0.5, 1 - x is at least 0.5, so that call ends at once. Nothing is known about x + 1.
    has(s, "ln(1.0 - x)");
    has(s, "reflected(x + 1.0)");
    lacks(section(all(), "cube"), "power(");
}
#[test]
fn struct_constants_are_read() {
    has(section(all(), "standardized"), "(x - 0.5) / 2");
}
#[test]
fn constant_tables_are_read() {
    let s = section(all(), "horner_table");
    has(s, "3.0");
    has(s, "0.25");
    lacks(s, "const &");
    let s = section(all(), "over_factorial");
    has(s, "80 values");
    lacks(s, "NOT MODELLED");
}
#[test]
fn methods_carry_the_name_of_their_type() {
    has(all(), "fn Normal::log_density(self, x)");
}
#[test]
fn measuring_long_loops_is_bounded_and_says_so() {
    let (out, seconds) = timed(&["--error", "--fn", "slow_sum", "--range", "x=10..1e7"]);
    has(&out, "inputs take too many rounds and are left out");
    assert!(seconds < 40, "{seconds} s");
}
#[test]
fn shared_parts_are_written_once_and_lines_stay_readable() {
    for f in ["pair_log", "pair_log_full"] {
        let s = section(all(), f);
        let longest = s.lines().map(|l| l.chars().count()).max().unwrap();
        assert!(longest < 400, "{longest} columns in:\n{s}");
        assert!(body_lines(s) < 130, "{} lines", body_lines(s));
    }
}
#[test]
fn error_handles_powers_that_are_exact() {
    let ranges = ["--range", "x=1..2", "--range", "mean=3..4"];
    let (out, seconds) = timed(&[&["--error", "--fn", "skew_term"][..], &ranges].concat());
    assert!(worst_and_typical(&out).0 > 14.0);
    assert!(seconds < 40, "{seconds} s");
}
#[test]
fn recursion_that_ends_after_one_step_is_opened() {
    lacks(section(all(), "upper_tail"), "tail_prob(");
    lacks(section(all(), "upper_tail"), "--x");
    // Conditions already decided by an earlier one are gone, but NaN keeps its own branch.
    let s = section(all(), "side");
    lacks(s, "9.0");
    has(s, "3.0");
}
/// Twenty random inputs miss these; the search has to find them.
#[test]
fn error_searches_for_bad_inputs() {
    let out = lens(&[
        "--fn",
        "log_normal_variance",
        "--fn",
        "relative_gap",
        "--error",
        "--samples",
        "20",
    ]);
    let variance = section(&out, "log_normal_variance");
    assert!(worst_and_typical(variance).0 < 1.0, "{variance}");
    let gap = section(&out, "relative_gap");
    assert!(worst_and_typical(gap).0 < 3.0, "{gap}");
    has(gap, "searched");
}
#[test]
fn the_search_stays_inside_the_given_ranges() {
    let args = [
        "--fn",
        "log_normal_variance",
        "--error",
        "--range",
        "scale=0.5..2",
        "--range",
        "location=0..1",
    ];
    let out = lens(&args);
    assert!(worst_and_typical(&out).0 > 14.0, "{out}");
}
/// Every formula loses digits next to a root; that is the input's doing, not the formula's.
#[test]
fn the_search_does_not_blame_a_formula_for_its_roots() {
    lacks(&measured(&["near_root"], &["x=1..2"]), "the formula itself loses");
}
/// The high-precision side was wrong here, and blamed the program.
#[test]
fn the_reference_is_right_for_tiny_results_and_exact_zeros() {
    let names = ["bell", "quantile_at_zero", "zero_to_a_power", "exact_zeros", "over_signed_zero"];
    let ranges = ["x=0..0", "p=0..0", "shape=1e-8..1", "scale=-2..-1"];
    let mut out = measured(&names[1..3], &ranges);
    out += &measured(&["bell"], &["x=38..38.6"]);
    out += &measured(&["exact_zeros"], &["x=1..1"]);
    out += &measured(&["over_signed_zero"], &["x=-2..-1"]);
    for name in names {
        let s = section(&out, name);
        assert!(worst_and_typical(s).0 > 15.0, "{s}");
    }
}
/// A result that rounds to 1 in high precision too is not 1.
#[test]
fn the_reference_asks_for_more_bits_when_a_result_only_rounds_to_a_short_number() {
    for (name, range) in [("tail_of_tanh", "x=100..120"), ("growth", "x=1e-90..1e-80")] {
        let out = measured(&[name], &[range]);
        assert!(worst_and_typical(&out).1 < 1.0, "{out}");
    }
}

// ---- the complete view: what can stop the calculation, and what it computes for nothing
#[test]
fn checks_are_shown_next_to_the_calculation() {
    let s = section(all(), "trimmed_mean");
    has(s, "needs skip < 4");
    has(s, "skip is too large");
    // `xs.len() - skip` stops the program when it would be negative.
    has(s, "needs len(xs) >= skip");
    has(s, "needs i@L1 < len(xs)");
    let s = section(all(), "strict_ln");
    has(s, "needs x > 0.0 if strict");
    has(s, "x must be positive");
}
#[test]
fn checks_inside_calls_are_shown_in_terms_of_the_arguments() {
    let s = section(all(), "must_have_a_root");
    has(s, "needs x >= 0.0");
    has(s, "x is negative");
    // Where the user's code is, not where std stops.
    has(s, "must_have_a_root lib.rs");
    has(section(all(), "std_dev"), "needs len(xs) >= 1");
    has(section(all(), "average_step"), "needs steps != 0");
}
#[test]
fn checks_that_always_hold_are_not_shown() {
    for name in ["trace_of_product", "update", "strict_ln"] {
        lacks(section(all(), name), "needs len");
        lacks(section(all(), name), "may overflow");
    }
}
#[test]
fn a_check_is_listed_once_and_not_next_to_a_stronger_one() {
    let s = section(all(), "linear1d");
    has(s, "needs (i'2 + 1) < len(vals)");
    lacks(s, "needs i'2 < len(vals)");
    let s = section(all(), "rectilinear2d_weights");
    assert_eq!(s.matches("needs i < 4").count(), 1, "{s}");
}
#[test]
fn values_that_go_nowhere_are_named() {
    let s = section(all(), "unit_price");
    has(s, "never used: with_tax (unit_price lib.rs");
    has(s, "argument tax");
    lacks(s, "used: price");
    has(section(all(), "mean_only"), "never used: squares");
    // interpn stores both and uses neither: linear extrapolation is the same formula.
    has(section(all(), "linear1d"), "never used: stop (new mod.rs:88), extrap (at mod.rs:122)");
    for name in ["update", "std_dev", "trimmed_mean", "sqrt_newton", "horner", "gap_above"] {
        lacks(section(all(), name), "never used");
    }
}
#[test]
fn nothing_is_called_unused_when_part_of_the_function_is_not_modelled() {
    let s = section(all(), "through_a_pointer");
    has(s, "NOT MODELLED");
    lacks(s, "-- never used");
}
#[test]
fn messages_are_shown() {
    has(section(all(), "root_or_why"), "Err(\"negative\")");
}
