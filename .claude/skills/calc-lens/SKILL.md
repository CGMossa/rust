---
name: calc-lens
description: Use when a numerical calculation in Rust has to be checked or understood as a whole, across all the functions it calls. Triggers include "calc-lens", "lens this", "show the whole calculation", "is this formula right", "does the code match the paper or the documentation", unused intermediate values, wrong index, unit, sign or branch, a hidden panic or integer overflow, and loss of accuracy or cancellation.
---

# calc-lens: check a whole calculation

calc-lens prints everything that goes into a function's result, across every call, as formulas, loops and branches, and
says what it leaves out. A wrong formula can be computed very precisely, so read the view first and measure digits last.

## Run it

Nothing is compiled on the Mac. The script copies the crate and the current calc-lens to the Linux machine `heaviside`,
builds there and prints the result. The first build takes minutes, later runs seconds.

```bash
bash <folder of this skill>/scripts/run.sh ROOT --fn NAME               # the whole calculation
bash <folder of this skill>/scripts/run.sh --a2 ROOT --fn NAME          # code that belongs to A2-AI
bash <folder of this skill>/scripts/run.sh --member crates/x ROOT ...   # one crate of a workspace
bash <folder of this skill>/scripts/run.sh --record cases ROOT --check cases.txt
```

**A2-AI code only runs with `--a2`** (account `heaviside-a2`), and its code, names and output stay out of the public rust fork.
If the script refuses a crate, add `--a2`; do not work around it.

Use this script, not a `calc-lens` binary found on heaviside: those can be old.

| Option | For |
|---|---|
| `--fn NAME` | functions whose name contains NAME |
| `--with T=f64 --with N=3` | generic functions |
| `--stop NAME`, `--depth N` | a shorter view: keep calls closed |
| `--fold` | hide index arithmetic; read it at least once, a wrong index is a wrong result |
| `--error --range x=0..1 --range p.cl=1..9 --range "len(xs)=2..9"` | correct digits, line by line; `p.cl` is a struct field |

## Check in this order

1. **Full view.** Run `--fn NAME` without `--depth` or `--fold`.
2. **What is missing.** Read the `--` lines at the end before trusting the rest:
   - `NOT MODELLED`, `kept closed`, `gave up`: that part is unchecked. Lens the function behind it by itself (`--fn`), and say so
     if something stays open. One such call also makes `--check` and `--error` fail for the whole function. For a call through a
     function pointer, replace it by a `match` in your copy, and compare that copy with the original on the same inputs.
   - `never used`: often a correction that was computed and then forgotten. A value that one branch uses and another forgets gets
     no such line, so follow each intermediate value through every branch.
   - `needs`, `may overflow`: does the caller guarantee it, and does the documentation say so?
3. **Compare with the intended formula**, taken from the documentation, the paper or the user, not from the code. Go term by term:
   factors, signs, units, exponents, logarithm base, first and last index, `<` or `<=`, every branch. No intended formula? Ask for it.
4. **Two comparisons on recorded inputs** (next section): the lens with the program, and the program with the intended formula.
5. **Compare a few printed lines with the source.** `--check` tests the lens's own formulas, not the printed text. Look where names
   repeat (`x`, `x'2`).
6. **`--error`** with realistic ranges, and again right next to every threshold in the view (`abs(ka - ke) < 1e-6`: just outside
   it). That is where digits get lost, and ordinary ranges miss it. A high score only means that no bad input was found. Compare the worst case with
   "rounding the inputs alone", and check that it satisfies the `needs` lines: made-up lists can differ in length. The `!!` lines are places to look, not findings.

## Recorded inputs

Leave the user's crate alone: work in a copy in the scratchpad, and add `examples/cases.rs` there. Take inputs for **every
branch** in the view, limits and long enough lists included: "0 differ" says nothing about a branch that no input reached. Random numbers never hit a near-equality such as `|a - b| < 1e-6`: compute one input from the
other there. Arguments are numbers (`d` or `s` and the bits for f64 or f32, plain integers) and lists of
them. For struct or boolean arguments add a `pub fn` to the copy that takes numbers.

```rust
use auc_demo::auc;
/// Written from the documentation: sum of (t[i] - t[i-1]) * (c[i] + c[i-1]) / 2.
fn intended(t: &[f64], c: &[f64]) -> f64 {
    (1..t.len()).map(|i| (t[i] - t[i - 1]) * (c[i] + c[i - 1]) / 2.0).sum()
}
fn d(x: f64) -> String { format!("d{:x}", x.to_bits()) }
fn list(x: &[f64]) -> String { format!("[{}]", x.iter().map(|x| d(*x)).collect::<Vec<_>>().join(",")) }
fn main() {
    let (mut seed, mut wrong) = (0x9E3779B97F4A7C15u64, 0);
    let mut unit = || { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed >> 11) as f64 / (1u64 << 53) as f64 };
    for n in 0..200 {
        let len = n % 12; // 0 and 1 points are branches too
        let mut t: Vec<f64> = (0..len).map(|_| 24.0 * unit()).collect();
        t.sort_by(f64::total_cmp);
        let c: Vec<f64> = (0..len).map(|_| 10.0 * unit()).collect();
        let (got, want) = (auc(&t, &c), intended(&t, &c));
        if (got - want).abs() > 1e-12 * want.abs() {
            wrong += 1;
            if wrong == 1 { eprintln!("t={t:?} c={c:?}: program {got}, intended {want}") }
        }
        println!("auc\t{}\t{}\t=>\t{}", list(&t), list(&c), d(got)); // stdout becomes cases.txt
    }
    eprintln!("{wrong} of 200 differ from the intended formula");
}
```

`&mut` arguments add their final value after the result, separated by a tab.

## Report

- **Wrong:** file:line, what the code does, what was intended, an input that shows it.
- **Right:** which parts were compared with the intended formula, and which branches the inputs reached.
- **Not checked:** everything the lens left out, and what was done about it.
- **Accuracy:** fewest digits, the input, how many inputs were tried.

Before reporting a problem in someone else's crate, confirm it without the lens and search the existing issues.

Details and limits: `mir-lens/calc-lens/README.md` in the rust checkout on `claude-dev`. For the raw inlined MIR use `/mir-lens`.
The skill exists twice, in that checkout under `.claude/skills/` and in `~/.claude/skills/`: keep them the same.
