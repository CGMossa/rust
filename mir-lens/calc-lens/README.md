# calc-lens

Shows the whole calculation of a numerical function, across every call it makes, so that it can be checked:
the formulas, loops and branches, what must hold for it to finish, and what it computes for nothing.

```text
fn std_dev(xs)
  loop L1 from acc = -0.0, i = 0                         ← fold macros.rs:274
    while i@L1 != len(xs)
    acc ← acc@L1 + xs[i@L1]                              ← fold macros.rs:274
    i ← i@L1 + 1                                         ← fold macros.rs:278
  m = acc@L1 / (len(xs) as f64)                          ← variance lib.rs:62
  loop L2 from acc = -0.0, i = 0                         ← fold macros.rs:274
    while i@L2 != len(xs)
    acc ← acc@L2 + ((xs[i@L2] - m) * (xs[i@L2] - m))     ← fold macros.rs:274
    i ← i@L2 + 1                                         ← fold macros.rs:278
  RESULT = sqrt(acc@L2 / ((len(xs) - 1) as f64))
  -- needs len(xs) >= 1                                  ← variance lib.rs:64: would be negative
```

`x@L1` is the value of `x` in the current pass of loop L1, and after the loop its final value.

## Use

```sh
cargo build                                  # needs the pinned nightly, no patched rustc; the first time also `m4`
calc-lens path/to/crate                      # every function that takes or gives floats
calc-lens --fn std_dev --depth 0 .           # only the outermost calls
calc-lens --fn std_dev --depth 0 --expand variance .   # open one of them
calc-lens --fn update --stop normalize .     # keep one call closed
calc-lens --check cases.txt .                # evaluate the formulas on recorded cases
calc-lens --fn lerp --with T=f64 --with N=3 .  # generic functions, with these types and sizes
calc-lens --fn linear1d --fold .             # hide the index arithmetic, and say what was hidden
calc-lens --fn linear1d --error .            # how many digits are still correct, line by line
```

Index arithmetic is shown unless `--fold` is given: a wrong index is a wrong result.

Start with `--depth 0` and open calls one at a time. For a library, write a small crate with one
plain function per calculation of interest, as `tests/fixtures` does for interpn.

## What the formulas do not show

Lines that start with `--` come after the result:

| Line | Meaning |
|---|---|
| `needs skip < 4 if strict` | The program stops unless this holds: an assert, an `unwrap`, an index, a division by zero, or an unsigned subtraction. The place and the message follow. |
| `may overflow, in any step: ...` | Integer arithmetic that stops a debug build, and wraps in a release build. |
| `never used: with_tax (...), argument tax` | A named value or an argument on which neither the result nor a check depends. |
| `perhaps never used` | The same, but part of the function is not modelled, so it may be used there. |
| `kept closed, or the whole would be too big: ...` | Calls that are only shown by name. What they need is not listed. See inside with `--fn NAME`. |
| `NOT MODELLED: ...` | What the lens could not follow. |

Repeated checks are listed once, and a check is left out if a stronger one is listed. The standard library's checks of its
own workings are only counted. `--check` also tests that every check outside a loop holds for the recorded cases.

## How accurate is each line?

`--error` runs the calculation twice on sampled inputs: in floats, and with 256 bits or more (MPFR). The column
on the left is the smallest number of digits that were still correct (a `f64` has 16, a `f32` 7.2).

```text
fn linear1d(start, step, vals, x)   (left: correct digits, the fewest found)
  16.0  x0 = start + (step * v'2)                              ← at mod.rs:125
  15.9  x1 = x0 + step                                         ← at mod.rs:126
   8.2  slope = (y1 - y0) / (x1 - x0)                          ← eval_one linear.rs:30
  200 random and 245 searched inputs: fewest correct digits found 8.1, typically 9.2
    there, rounding the inputs alone would leave 8.0
    loses up to 7.8 digits: `x1 - x0`  [eval_one linear.rs:30]
```

Compare the fewest digits with "rounding the inputs alone". If they are close, no formula does much better on those
inputs. If the result has far fewer digits, the formula loses them.

After the random inputs it searches for bad ones: zero, values near 1, the ends of the ranges, pairs that nearly
agree, and then steps from the worst inputs so far. It looks for digits the *formula* loses, because next to a root every
formula loses some. **A low score is a fact about that input. A high score is not a guarantee**: it says
that no bad input was found.

- **Choose the inputs.** `--range x=0..1`, `--range 'len(xs)=5..20'`, `--range self.sd=0.1..10`, `--samples 1000`.
  Without a range, inputs run from 1e-8 to 1e8 in size, which is often far outside what the function is for.
- Inputs count as exact. So do constants, except that a rounded π, e, ln 2 or √2 stands for the real one.
- Both runs take the same branches. Where exact arithmetic would have decided otherwise, that is reported.
- The reference follows the same steps. It shows rounding errors, not a wrong formula or a series cut too early.
- An error term that should be zero, as in compensated sums, shows 0 digits. Look at the result there.
- A result too large or too small for the format counts as correct if it is the nearest the format has.

Lines starting with `!!` are hazards: a division undone by a multiplication, a step added and then
subtracted, a stopping test on a rounded difference, `ln` of a sum near 1, and `x + sqrt(x*x + c)`.
They are places to look, not proven errors.

## Can the output be trusted?

`--check` evaluates the lens's own copy of the formulas on recorded inputs and compares with the compiled program,
bit for bit. The tests do this for some 30 functions with 200 inputs each. It leaves two gaps:

- **The printed text.** Printing comes after, and a passing check does not cover it. Twice, one printed name stood for
  two values while every check passed. The tests now look for that, but still compare a few lines with the
  source, above all where names repeat (`x`, `x'2`).
- **Branches that no recorded input reaches.** Record inputs for every branch.

The lens lists what must hold, and assumes that it does and that loops end. What it cannot follow is printed
as `⟨…⟩` and listed after `NOT MODELLED`. Treat such a function as not analysed.

## Does it find real bugs?

Ten accuracy bugs that were found and fixed in published Rust code, with the formula before and after the
fix (`tests/fixtures/src/history.rs`). Fewest digits found with 200 random inputs in an ordinary range and the search.

| Bug | Before | After | `!!` before | `!!` after |
|---|---:|---:|---|---|
| std `acosh` | 8.6 | 10.2 | yes | yes |
| std `f32::to_degrees` | 6.9 | 7.2 | | |
| featrs Yeo-Johnson transform | 2.9 | 15.3 | | |
| apex-solver L1 loss | 11.6 | 15.6 | | |
| apex-solver Cauchy loss | 2.1 | 15.5 | yes | |
| apex-solver Welsch loss | 2.3 | 15.5 | | |
| scirust Weibull distribution | 0.0 | 15.5 | | |
| scirust Rayleigh quantile | 4.7 | 15.7 | yes | |
| gridcraft loan payment | 9.8 | 15.4 | | |
| xsf-rust `log_softmax` | 0.0 | 14.4 | yes | |

The measurement tells all ten apart. The `!!` patterns catch four of them, so use `--error` to decide. The fixed
`acosh` is flagged too, and rightly: it still loses digits very close to 1 (`ln_1p` would keep them; std has since
moved to the C library's version). The tests also cover three versions of std's `asinh`.

On whole crates, with `--error`: statrs (636 functions, 515 measured) takes about two minutes, interpn (136) too.
Of these, 26 and 25 are too big to open as a whole. Their heaviest calls stay closed, and they get no score, since
the inputs that avoid a closed call say nothing about it. In statrs it found the accuracy losses in `Exp::cdf`, `Cauchy::sf` and `Laplace::ln_pdf`,
which others had already reported (issues 492, 473, 453). "Gave up" means that even this did not help; try `--stop`, `--depth` or fixed sizes.

## How it works

It walks MIR through `rustc_public`, following calls on demand with symbolic values, and prints only what the
result depends on. The older `mir_lens.py` inlined everything first and then filtered.
Lines printed for the calculation:

| Function | `mir_lens.py --fp-core` | calc-lens |
|---|---:|---:|
| `update` | 4 | 1 |
| `sqrt_newton` | 13 | 4 |
| `std_dev` | 25 | 10 |
| interpn `linear1d` | 60 | 12 |
| interpn `multilinear2d` | 172 | 28 |

`src/walk.rs` and `src/walk/` are the walker (`flow` branches and loops, `checks`, `calls`, `values`, `memory`, `types`),
`expr.rs` the expression graph, `eval.rs` the check, `error.rs` the measurement, `hazard.rs` the rules, `print.rs` the output.
