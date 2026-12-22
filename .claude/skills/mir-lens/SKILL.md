---
name: mir-lens
description: Run the numerical-accuracy "inlined-calculation lens" on a crate - flatten a numerical computation across all function boundaries via forced MIR inlining and pretty-print the composed floating-point expressions. Use when the user wants to see the "full code" / composed calculation of numerical or simulation code, review floating-point accuracy (cancellation, divide/rescale round-trips, convergence stopping criteria), or says "lens", "mir-lens", or "show the inlined calculation".
---

# The inlined-calculation lens

_A portable copy of this skill is installed at
`~/.claude/skills/mir-lens/SKILL.md` (absolute paths), so `/mir-lens` works
from any project directory on this machine — keep the two in sync when
editing. This project copy only exists on `claude-dev` or after the AI-files
dump on a feature branch._

Shows the *composed* floating-point computation of a program — every call
flattened into its caller (post-inlining, post-monomorphization MIR), loops
kept as loops — so a reviewer can spot accuracy hazards that live across
function boundaries. Full background: `numerical-accuracy-lens.md` (repo
root, claude-dev). Pretty-printer: `mir-lens/mir_lens.py`.

## Use calc-lens first

`mir-lens/calc-lens` (on `claude-dev`) replaces the recipe below for most work. It follows calls on
demand, prints only what reaches the result, flags hazards, and needs no patched rustc.

```bash
calc-lens --fn NAME --depth 0 path/to/crate          # start with the outermost calls
calc-lens --fn NAME --depth 0 --expand CALLEE path   # open one call at a time
calc-lens --check cases.txt path                     # compare the formulas with the real program
calc-lens --fn NAME --error --range x=0..1 path      # correct digits per line, measured
calc-lens --fn NAME --with T=f64 --with N=3 path     # generic functions
calc-lens --fn NAME --fold path                      # hide index arithmetic (shown by default: it can be wrong too)
```

Decide with `--error`, not with the `!!` patterns alone: on ten historical bugs it told all ten from their fixes,
the patterns caught four. It tries random inputs and then searches for bad ones, but a high score only means none was
found. Give realistic `--range`s, and compare the worst case with
"rounding the inputs alone" before calling something a bug. Check a finding independently before reporting it.

Anything listed after `NOT MODELLED` was not analysed. Its README has the details.
Use the older recipe below when calc-lens cannot model a function, or to see the full inlined MIR.

## Prerequisites

- Toolchain `rust-mir-lens` must exist (`rustup toolchain list`). It is a
  snapshot of the `inline-mir-depth-limit-flags` branch build at
  `build/host/stage1-mir-lens`, and carries the two non-upstream flags the
  recipe needs (`-Zinline-mir-history-depth-limit`,
  `-Zinline-mir-top-down-depth-limit`).
- Branches (all on `origin` = CGMossa/rust):
  `inline-mir-depth-limit-flags` is the compiler patch alone (upstream-PR
  candidate); `mir-lens-for-science` is that commit + `mir-lens/` (printer,
  `README.md`, intro, design notes) — the branch colleagues clone. The
  printer and design notes exist **twice**: here on `claude-dev`
  (`mir-lens/`, `numerical-accuracy-lens.md` at the root) and on
  `mir-lens-for-science` (all under `mir-lens/`). After changing either
  copy, commit the same change to the other and push both.
- **If missing** — `./x clean` deletes everything under `build/host/`
  except LLVM, *including this snapshot*: rebuild and re-snapshot —
  ```bash
  git switch mir-lens-for-science   # same compiler; keeps mir-lens/ in the tree
  ./x build library
  cp -Rc build/host/stage1 build/host/stage1-mir-lens   # APFS clone
  rustup toolchain link rust-mir-lens build/host/stage1-mir-lens
  ```
  Never point the link at the mutable `build/host/stage1` — snapshot first
  (other experiments rebuild that directory).

### Availability / pinning (verified 2026-08-07)

- The link is **machine-local**: rustup can run it (`cargo +rust-mir-lens`,
  `rustup run rust-mir-lens`) but not download it. Another machine rebuilds
  the branch and links its own snapshot (commands above).
- A project can pin it with `rust-toolchain.toml`:
  ```toml
  [toolchain]
  channel = "rust-mir-lens"
  ```
  Custom linked names are valid channels; `rustup which rustc` then resolves
  to the snapshot, and since stage1 ships no cargo, rustup falls back to
  the cargo of the first *installed* of nightly → beta → stable — not the
  default toolchain (here: nightly cargo 1.100 although stable is default;
  rustup prints `info: falling back to …`). For a specific cargo, use
  `RUSTC=$(rustup which --toolchain rust-mir-lens rustc) cargo …`
  (verified 2026-10-05).
- Pinning only makes the flags *available* — the lens is still the explicit
  recipe invocation below. Do NOT bake the recipe's RUSTFLAGS into a
  project's `.cargo/config.toml`; they would distort every normal build.

## Recipe

From the target crate's directory (a scratch wrapper crate with one thin
`pub fn` per computation of interest works best — see "Scoping" below):

```bash
RUSTFLAGS="-Zcross-crate-inline-threshold=always" \
  cargo +rust-mir-lens rustc --release -- \
  -Zmir-opt-level=2 -Zinline-mir=yes \
  -Zinline-mir-threshold=100000 -Zinline-mir-hint-threshold=100000 \
  -Zinline-mir-history-depth-limit=64 -Zinline-mir-top-down-depth-limit=100000 \
  -Zinline-mir-preserve-debug=yes \
  --emit=mir=lens.mir
```

- `--emit=mir=<path>` writes exactly one file at a known path (relative
  paths resolve against the workspace root, where cargo runs rustc). Don't
  go hunting in the target dir: where a bare `--emit=mir` lands depends on
  the cargo version — nightly cargo 1.100 (new build-dir layout) puts it in
  `<target>/release/build/<crate>/<hash>/out/`, not `release/deps/`, and
  this machine's target dir is `/Users/elea/.cargo-target` anyway
  (verified 2026-10-05).
- Cargo skips the rustc run when nothing changed, so `touch src/lib.rs` to
  force a re-emit.
- `RUSTFLAGS` must carry `-Zcross-crate-inline-threshold=always` so
  *dependencies* encode their MIR for inlining; the other flags go after
  `--` (leaf crate only).

### Flag guidance

- `history-depth-limit=64` is the sweet spot. Large values (10000+) can send
  compile time pathological on generic-heavy crates (polymorphic-recursion
  unrolling) — nalgebra went >5 min at 10000, 2.5 s at 64.
- `top-down-depth-limit` is safe to set huge; history is what guards
  recursion.
- `-Zinline-mir-preserve-debug=yes` is required or callee variable names are
  dropped and the pretty-printer prints `_171` instead of `t`.
- Sanity check that inlining worked: `grep -c "inlined" out.mir` should be
  large; list what *stayed* calls with
  `grep -oE '= [A-Za-z_][^(]*\(' out.mir | sort | uniq -c | sort -rn` —
  only intrinsics (`ctpop`, `saturating_sub`, `float_to_int_unchecked`,
  `cold_path`) and panic paths should remain. Named library functions in
  that list mean the flags/toolchain aren't being picked up.

## Pretty-printing

```bash
python3 mir-lens/mir_lens.py <file>.mir --fn <substring>            # one function, full
python3 mir-lens/mir_lens.py <file>.mir --fn <substring> --fp-core  # float dataflow only
python3 mir-lens/mir_lens.py <file>.mir --fn <substring> --scope <callee-substring>
python3 mir-lens/mir_lens.py <file>.mir --fn <substring> --floor libm --floor <callee>
```

- `--fp-core` drops non-float statements and panic/fmt machinery (~100:1
  noise reduction) but keeps each surviving block's control flow, so loops
  stay readable: `(loop head)` blocks show their exit condition even when
  it's iterator plumbing, and `[loop back-edge]` gotos are kept.
- `--scope` is a dataflow slice: statements whose inlining chain contains a
  match (so callees inlined *into* the scoped fn count), **plus** statements
  consuming values that scope produced (so the criterion that *uses* a
  scoped result is included). Combine with `--fp-core` to drop the iterator
  plumbing. Provenance tags print as `← callee::path` (innermost callee)
  with generics stripped, so filter by bare names (`delimit_subproblem`,
  not `SymmetricEigen::<f64>::delimit_subproblem`).
- `--floor` (repeatable) is the abstraction floor: statements whose
  inlining chain matches collapse into one `⟨callee: N stmts elided⟩` marker
  (labelled by the outermost match) — use it to keep libm/builtin internals
  symbolic (`--floor libm`) or to hide an already-reviewed helper.
- Known printer gaps: some `Result`/`ControlFlow` enum plumbing still shows
  (full folding needs tier-2 expression-DAG reconstruction). Provenance is
  the scope that *declares* a statement's destination local, and the inliner
  reuses caller locals for callee arguments — so e.g. `f64::clamp`'s body
  is tagged with its caller and `--floor clamp` can't reach it; values
  flowing out of a floored scope may print as raw `_N` locals.

## Scoping the analysis

Never lens a whole application. Make a scratch crate depending on the
library under review, with one thin wrapper per computation of interest
(`pub fn` taking/returning plain floats/arrays), and lens that. Prefer small
crates (e.g. interpn) over heavyweight generic stacks (nalgebra) for
exploratory passes; bring in the big ones only for targeted questions.

For a **permanent home inside the reviewed repo**, a library-type example is
the scratch crate's equivalent: `examples/mir_lens.rs` plus
`[[example]] name = "mir_lens"` / `crate-type = ["lib"]` in Cargo.toml (a lib
target makes every `pub fn` a codegen root; a bin would dead-code them
without a `main` calling each with runtime args). Invoke the recipe as
`cargo +rust-mir-lens rustc --release --example mir_lens -- <flags>` (with
`--emit=mir=lens.mir` as above), and `cargo test` builds
examples so the wrappers track the crate API. Do **not** house the wrappers
in a feature-gated module of the library itself: that makes the whole
library the leaf crate and the inline flags then chew every function in it —
on numsense (pulls faer + nalgebra) that build was killed after 25+ min,
vs ~2 s as an example. Working reference: numsense's `just lens`
(verified 2026-08-10).

## What to look for in the output

- Subtractions of near-equal quantities in loop-head criteria (cancellation
  exactly when the residual is smallest).
- A `Div` whose result is later multiplied by the same factor
  (divide→rescale round-trips across function boundaries).
- Values recomputed from rounded intermediates instead of propagated
  (e.g. `x0 = start + step*floor(i)` feeding `loc - x0`).
- Casts down and back up across API boundaries; float constants shown at
  their true value (`1e-12` prints as `9.9999999999999998E-13`).
