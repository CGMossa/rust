# `function_sections` is off for windows-gnu

- **Project:** rust-lang/rust, `compiler/rustc_target/src/spec/base/windows_gnu.rs`
- **Our copy:** branch `enable-windows-gnu-function-sections` (`cb3226e7f1f`), merges cleanly
- **Full data:** `win-gnu-fs-validation/REPORT.md`

**What is wrong.** The base spec still says `function_sections: false` with a `FIXME(#13846)`.
That issue was closed in 2017. The binutils limitation it refers to is long fixed. rustc already
passes `--gc-sections` for executables, but there is nothing smaller than an object file to collect.

**Evidence.** Binary size with it on: 7% smaller with GNU ld, 68% smaller with rust-lld.

**Side effect to disclose.** Crates that rely on `#[used]` statics in special sections can lose them.
linkme is already broken this way on windows-gnu today, see [linkme-windows-gnu](linkme-windows-gnu.md).

**Before it can be filed**
1. A run on real Windows. Everything so far was cross-linked and inspected, never executed there.
2. A reviewer who agrees beforehand to an LLM-assisted change, or a version Mossa writes from scratch.
   The code is one flag. The comment and commit message on our branch are Claude-written and cannot be used.
3. A description written by Mossa.

**Open question.** Whether maintainers want the flag alone, or only together with a move to rust-lld.
