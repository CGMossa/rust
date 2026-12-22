# statrs: tails and small scales lose digits

- **Project:** statrs-dev/statrs, commit 55dfea2
- **Found with:** `calc-lens --error` over the whole crate. Checked independently in 60-digit decimal arithmetic.

| Function | Formula in the code | Input | Correct digits |
|---|---|---|---:|
| `Exp::cdf` | `1 - exp(-rate*x)` | rate 1, x = 1e-6 / 1e-9 / 1e-12 | 10.8 / 7.6 / 4.7 |
| `Cauchy::sf` | `atan((location-x)/scale)/pi + 0.5` | x = 1e4 / 1e6 / 1e8 | 12.7 / 10.4 / 8.2 |
| `LogNormal::variance` | `(exp(s2) - 1) * exp(2*location + s2)` | scale = 1e-2 / 1e-4 / 1e-6 | 12.4 / 8.0 / 4.1 |
| `Laplace::ln_pdf` | `ln(exp(-d)/(2*scale))` | distance 800, scale 1 | gives -inf, true value -800.7 |

**Forms that keep the digits:** `-exp_m1(-rate*x)` and `atan(scale/(x-location))/pi` for large x, both
checked at about 16 digits. For the other two, `exp_m1(s2)` and the logarithm written out; not checked.

`Gumbel::ln_pdf` and `InverseGamma::ln_pdf` show the same pattern as `Laplace::ln_pdf` in the lens. They were not
checked independently.

**Already reported** (searched 2026-12-22): `Exp::cdf` is issue 492, `Cauchy::sf` is 473, and the `ln_pdf` functions
of Laplace and InverseGamma are named in 453. Nothing to add there. No issue found for `LogNormal::variance`
(its `skewness` also uses `exp(s2) - 1`).

## The one that is left: `LogNormal::variance` and `skewness`

Output of the real crate (commit 55dfea2, location 0, x86-64 Linux), compared with exact arithmetic:

| scale | `variance()` | true value | correct digits | `skewness()`, correct digits |
|---:|---:|---:|---:|---:|
| 1e-1 | 0.010151172942587642 | 1.015117e-2 | 14.0 | 14.3 |
| 1e-2 | 0.00010001500116677245 | 1.000150e-4 | 12.4 | 12.7 |
| 1e-4 | 1.0000000039225289e-8 | 1.000000e-8 | 8.0 | 8.3 |
| 1e-6 | 1.0000889005833413e-12 | 1.000000e-12 | 4.1 | 4.4 |
| 1e-8 | 0.0 | 1.000000e-16 | 0 | 0 |

**Cause:** both compute `exp(s2) - 1` with `s2 = scale * scale`. For small `s2` the 1 swallows its digits.
**Fix:** `s2.exp_m1()` in both. Checked on the same inputs: 15.8 digits or more everywhere.

**State:** not reported. The repository has no contributing guide and its README says nothing about AI-assisted reports.
