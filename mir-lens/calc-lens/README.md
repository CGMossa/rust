# calc-lens

Shows what a numerical function computes, across every call it makes, and nothing else.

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
```

`x@L1` is the value of `x` in the current pass of loop L1, and after the loop its final value.

## Use

```sh
cargo build                                  # needs the pinned nightly, no patched rustc
calc-lens path/to/crate                      # every public function that is not generic
calc-lens --fn std_dev --depth 0 .           # only the outermost calls
calc-lens --fn std_dev --depth 0 --expand variance .   # open one of them
calc-lens --fn update --stop normalize .     # keep one call closed
calc-lens --check cases.txt .                # evaluate the formulas on recorded cases
```

Start with `--depth 0` and open calls one at a time. For a library, write a small crate with one
plain function per calculation of interest, as `tests/fixtures` does for interpn.

Lines starting with `!!` are hazards: a division undone by a multiplication, a step added and then
subtracted, a stopping test on a rounded difference, `ln` of a sum near 1, and `x + sqrt(x*x + c)`.
They are places to look, not proven errors.

## Can the output be trusted?

`--check` evaluates the same expressions that are printed and compares with the compiled program,
bit for bit. The tests do this for 17 functions with 200 inputs each. The check covers the
expressions, not the printed text; names have a separate test.

The lens assumes no panic, no integer overflow, and that loops end. What it cannot follow is printed
as `⟨…⟩` and listed after `NOT MODELLED`. Treat such a function as not analysed.

It was tried on three versions of std's `asinh`. It flags the two old ones, each with the bug that was
later fixed, and says nothing about the fixed one from 2022.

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

`src/walk.rs` is the walker, `expr.rs` the expression graph, `eval.rs` the check, `hazard.rs` the rules,
`print.rs` the output.
