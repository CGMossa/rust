# linkme loses slice elements on windows-gnu

- **Project:** dtolnay/linkme, issue #25 "Test failures on pc-windows-gnu" (open, "help wanted")
- **Patch:** `win-gnu-fs-validation/linkme-test/linkme-gnu-gc-anchor.patch`
- **Notes:** `win-gnu-fs-validation/linkme-test/linkme-pr-draft.md`

**What is wrong.** With `--gc-sections`, GNU ld drops linkme's element sections. A release build
with three elements links with one. There is no error. `#[used]` keeps nothing at link time on this target.

**Fix.** Each element also places a reference in `.jcr`, a section that GNU ld's default script keeps.

**Evidence.** Checked by linking and inspecting the result: executables, a staticlib in a DLL,
generic code, and LTO. The issue may cover more failures than this one.

**Before it can be filed**
1. Run linkme's own test suite on real Windows with the patch.
2. Reapply it to the current release: it was written in August 2026, linkme is now 0.3.40.
3. Mossa decides whether to send Claude-written code, and says so in the pull request.
   There is no contribution guide at the top of its repository, so ask in the issue first.
