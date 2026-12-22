# interpn: slope on a regular 1-D grid divides by a rounded step

- **Project:** jlogan03/interpn, `src/one_dim/mod.rs`, `RegularGrid1D::at`
- **Found with:** `mir-lens/calc-lens`, on version 0.11.2. The code is the same on `main` today.

**What is wrong.** The grid computes `x1 = x0 + step`. Linear interpolation then computes the slope as
`(y1 - y0) / (x1 - x0)`. The subtraction does not give `step` back: its error is about
one rounding of `x0`, divided by `step`. No single function shows it. The addition and the subtraction are in
different files.

**Measured**, worst relative error of `x1 - x0` against `step`:

| Grid start | Error |
|---:|---:|
| 0 | 7e-15 |
| 1 | 1.1e-13 |
| 1e3 | 5.6e-11 |
| 1e6 | 5.5e-8 |
| 1e9 | 5.9e-5 |

It matters for grids far from zero with small steps, such as time stamps. The N-dimensional code
(`multilinear`) divides by `step` directly and does not have this problem.

**Likely fix.** Use the known `step` for regular grids instead of `x1 - x0`.

**Before reporting:** measure the error of the interpolated value itself, not only of the step.
The table bounds the slope, and the effect on the result depends on the data.
