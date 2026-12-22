# `CString::from_raw` docs: two missing links

- **Project:** rust-lang/rust, `library/alloc/src/ffi/c_str.rs`
- **Author:** Mossa. No LLM text in it, so the LLM policy does not block it.
- **Branch:** `cstr-from-raw-links`, one commit on upstream/main `834b3b6309a`

The docs of `CString::from_raw` mention `from_raw` twice as plain code, next to a linked
`CString::into_raw`. The commit makes both mentions links.

It is the first half of the old `minor_edits` commit, with two trailing spaces removed.
The other half, in `library/core/src/error.md`, is left out: it deletes the `[panic hook]` link
definition. `minor_edits` itself is unchanged.

**Checked on 2026-12-22:** `./x doc library/alloc` builds, the new links resolve, and `./x test tidy` passes.
