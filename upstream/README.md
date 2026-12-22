# Upstream units

One file per change that might be worth contributing somewhere. This checkout exists to explore
Rust for scientific computing, not to feed rustc. A unit staying in our fork is a fine outcome.

| Unit | Project | State | What it waits for |
|---|---|---|---|
| [cstr-from-raw-links](cstr-from-raw-links.md) | rust-lang/rust | ready, written by Mossa | Mossa opening it |
| [windows-gnu-function-sections](windows-gnu-function-sections.md) | rust-lang/rust | evidence done, change must be rewritten by hand | a run on real Windows, an agreed reviewer |
| [linkme-windows-gnu](linkme-windows-gnu.md) | dtolnay/linkme | patch tested by linking only | a run on real Windows, Mossa's decision |
| [interpn-regular-grid-step](interpn-regular-grid-step.md) | jlogan03/interpn | measured: only extrapolation loses digits | Mossa's decision to report it |
| [statrs-tail-accuracy](statrs-tail-accuracy.md) | statrs-dev/statrs | `LogNormal::variance` reported as issue 501; the rest was already known | an answer from the maintainers |
| [astro-float-subnormal](astro-float-subnormal.md) | stencillogic/astro-float | reported as issue 49, with a tested fix | an answer from the maintainer |

Staying in the fork:

| Work | Branch | Why |
|---|---|---|
| Unwind completion hook | `unwind-completion-hook` | New std API for one use, R's `longjmp`. Upstream would need an accepted API proposal first, and the code is Claude-written. |
| Inliner depth flags | `inline-mir-depth-limit-flags` | No longer needed: `mir-lens/calc-lens` runs on a stock nightly. |

## The rule that shapes these files

The [Rust project's LLM policy](https://forge.rust-lang.org/policies/llm-usage.html) bans LLM-written
PR descriptions, issue text, documentation and non-trivial comments in rust-lang repositories, even
after human editing. LLM-written code needs a reviewer who agreed beforehand, disclosure and tests.
Learning from LLM output and then writing your own version from scratch is allowed.

So the rust-lang units hold facts, measurements and open questions. They are not text to paste.
Other projects have their own rules; check them at the time.

Each unit says: what is wrong, the evidence, what would have to be written, and what is untested.
State checked on 2026-12-22 against rust-lang/rust `834b3b6309a`.
