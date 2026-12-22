# astro-float: `from_f64` reads a subnormal as half its value

- **Project:** stencillogic/astro-float, version 0.9.6. The code on the default branch is the same (2026-12-22).
- **Found with:** `calc-lens --error`, which uses astro-float as its reference and scored `exp(-742)` as wrong.

**What is wrong.** `BigFloatNumber::from_f64` (`astro-float-num/src/num.rs`) adds 1 to the exponent of normal numbers
only. Subnormals have the same scale as the smallest normal numbers, so theirs comes out one too low.

| Input | Value read / true value |
|---:|---:|
| 2.2250738585072014e-308 (smallest normal) | 1 |
| 1e-310 | 0.5 |
| 5e-324 | 0.5 |

`from_f32` was tried with 1e-40, a subnormal `f32`, and is right.

**State:** not reported. No matching issue found for "subnormal" or "from_f64". `calc-lens` scales such numbers by
2^64 first.
