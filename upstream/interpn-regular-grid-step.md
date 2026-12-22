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

**Effect on the interpolated value**, correct digits at worst. Checked twice: with `calc-lens --error` and with
exact fractions in Python (4,000 inputs, step 0.01, 12 values between 1 and 2):

| Grid start | Where | interpn | Dividing by `step` | Rounding the inputs alone |
|---:|---|---:|---:|---:|
| 0 | inside | 15.1 | 15.3 | 15.2 |
| 1e3 | inside | 11.0 | 11.3 | 11.0 |
| 1e6 | inside | 8.1 | 8.4 | 8.0 |
| 1 | outside | 11.0 | 13.0 | 12.8 |
| 1e3 | outside | 10.5 | 12.8 | 12.0 |
| 1e6 | outside | 5.8 | 8.7 | 8.3 |

**So:** inside the grid the result is as good as the inputs allow, and the fix gains little. Beyond the grid
(extrapolation, here 100 to 1,000 steps out) the slope error is multiplied by the distance and costs 2 to 3 digits.
This is a small improvement for extrapolation, not a serious bug.
