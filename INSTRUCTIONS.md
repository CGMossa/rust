# Unwind Completion Hook - Custom Rust Toolchain

This document describes how to use the custom Rust toolchain with the `unwind_completion_hook` feature.

## Installation

The toolchain has been linked as `rust-unwind-hook`. Verify with:

```bash
rustup toolchain list | grep unwind
rustup run rust-unwind-hook rustc --version
```

### Relinking (after rebuilding)

If you modify the code and rebuild, relink the toolchain:

```bash
./x build library/std
rustup toolchain link rust-unwind-hook build/host/stage1
```

## Usage

### Option 1: Per-project (recommended)

Create a `rust-toolchain.toml` in your project root:

```toml
[toolchain]
channel = "rust-unwind-hook"
```

Then use cargo normally:

```bash
cargo build
cargo run
```

### Option 2: Per-command

```bash
cargo +rust-unwind-hook build
cargo +rust-unwind-hook run
cargo +rust-unwind-hook test
```

### Option 3: Set as default

```bash
rustup default rust-unwind-hook
```

To revert:

```bash
rustup default stable
```

## API Reference

### Enable the feature

```rust
#![feature(unwind_completion_hook)]
```

### `set_unwind_hook`

Registers a hook called **after** all destructors have run during unwinding.

```rust
use std::panic;
use std::sync::Arc;

panic::set_unwind_hook(Arc::new(|info| {
    println!("Unwinding complete!");
    println!("Was caught by catch_unwind: {}", info.was_caught());

    // Access the panic payload
    if let Some(msg) = info.payload().downcast_ref::<&str>() {
        println!("Panic message: {}", msg);
    }
}));
```

### `take_unwind_hook`

Unregisters the current hook and returns it (`None` if no custom hook is
registered). The hook is an `Arc`, so it can be re-registered as-is:

```rust
let old_hook = panic::take_unwind_hook();      // Option<Arc<_>>
if let Some(hook) = old_hook {
    panic::set_unwind_hook(hook);              // restore
}
```

The `Arc` storage is deliberate: the runtime invokes the hook *without*
holding the lock, so a diverging hook does not block other threads from
calling `set_unwind_hook`/`take_unwind_hook`.

### `UnwindCompletionInfo`

The struct passed to the hook:

| Method | Returns | Description |
|--------|---------|-------------|
| `payload()` | `&(dyn Any + Send)` | The panic payload |
| `was_caught()` | `bool` | `true` = recovered by a user `catch_unwind`; `false` = the panic ended the thread's normal execution (thread/main root, or non-unwinding abort) |

## Example: FFI Handoff

The primary use case - hand control to an FFI function after Rust cleanup:

```rust
#![feature(unwind_completion_hook)]
use std::panic;
use std::sync::Arc;

extern "C" {
    fn ffi_take_control() -> !;
}

fn main() {
    panic::set_unwind_hook(Arc::new(|info| {
        // Only take over when the panic actually ends this thread's normal
        // execution; recovered (caught) panics keep running Rust code.
        if !info.was_caught() {
            // All Rust destructors on this unwind path have run at this point
            // (except in abort modes, where nothing unwinds).
            unsafe { ffi_take_control(); }
        }
    }));

    // Your code here...
    panic!("trigger cleanup and FFI handoff");
}
```

## Example: Logging

```rust
#![feature(unwind_completion_hook)]
use std::panic;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

static UNWIND_COUNT: AtomicUsize = AtomicUsize::new(0);

fn main() {
    panic::set_unwind_hook(Arc::new(|info| {
        let count = UNWIND_COUNT.fetch_add(1, Ordering::SeqCst);
        eprintln!(
            "[unwind #{}] completed, caught: {}",
            count,
            info.was_caught()
        );
    }));

    // This will trigger the hook
    let _ = panic::catch_unwind(|| panic!("test"));

    println!("Total unwinds: {}", UNWIND_COUNT.load(Ordering::SeqCst));
}
```

## Rebuilding

To rebuild after making changes:

```bash
# Fast check (type checking only)
./x check library/std

# Full build (required before using the toolchain)
./x build library/std

# Run tests
./x test library/std
```

## Behavior Notes

| Scenario | Hook called? | `was_caught()` |
|----------|--------------|----------------|
| `catch_unwind` catches panic | Yes (after unwinding) | `true` |
| Uncaught panic (main or spawned thread terminates; payload still delivered to `join()`) | Yes (after unwinding, on the panicking thread) | `false` |
| Runtime suspend-and-rethrow catch (`thread::scope` closure panic, TLS destructor cleanup) | No — invisible; the unwind continues and the hook fires where it finally lands | — |
| `panic = "abort"` mode | Yes (before abort) | `false` |
| `panic = "immediate-abort"` mode | Yes (before abort) | `false` |
| `!can_unwind` (e.g., extern "C" panic) | Yes (before abort) | `false` |
| Hook itself panics | Process aborts (double panic) | N/A |
| Hook never returns (`-> !`) | Program continues in hook | N/A |

**Note:** the hook fires exactly once per completed unwind. `true` means a user-level
`catch_unwind` recovered the panic; `false` means the unwind ended the thread's normal
execution — thread/main root (destructors ran) or a non-unwinding abort (destructors did
NOT run). The runtime's own suspend-and-rethrow catches (`thread::scope`, TLS destructor
cleanup) are invisible: the unwind continues past them and the hook fires where it finally
lands. Caveat: a user-level `resume_unwind` starts a new unwind of the same payload, so a
payload caught and re-thrown by user code reports once per user-level catch.

## Developer Instructions

### How the Toolchain Was Linked

The custom Rust compiler was built and linked as a rustup toolchain using:

```bash
# 1. Build the standard library (includes the unwind hook changes)
./x build library/std

# 2. Link the stage1 compiler as a rustup toolchain
rustup toolchain link rust-unwind-hook /Users/elea/Documents/GitHub/rust/build/host/stage1

# 3. Verify the toolchain is available
rustup toolchain list
rustup run rust-unwind-hook rustc --version
```

### Directory Structure

After building, the stage1 compiler is located at:

```text
/Users/elea/Documents/GitHub/rust/build/host/stage1/
├── bin/
│   ├── rustc
│   ├── rustdoc
│   └── ...
└── lib/
    └── rustlib/
        └── aarch64-apple-darwin/
            └── lib/
                ├── libstd-*.dylib    # Our modified std
                └── ...
```

### Bootstrap Configuration

The `bootstrap.toml` is configured for fast rebuilds:

```toml
change-id = "ignore"

[llvm]
download-ci-llvm = true      # Download pre-built LLVM

[build]
docs = false                 # Skip documentation

[rust]
incremental = true           # Faster rebuilds
codegen-units = 16
debuginfo-level = 0
debuginfo-level-std = 0
debug-assertions = false
debug-assertions-std = false
```

### Rebuilding After Changes

```bash
# Quick type check (~10-15 sec after first build)
./x check library/std

# Full rebuild (required to update the toolchain)
./x build library/std

# No need to re-link - rustup points to the build directory
```

### Unlinking the Toolchain

To remove the custom toolchain:

```bash
rustup toolchain uninstall rust-unwind-hook
```

### Files Modified for This Feature

| File | Changes |
|------|---------|
| `library/std/src/panic.rs` | Added `UnwindCompletionInfo` struct, module docs, re-exports |
| `library/std/src/panicking.rs` | Added `UNWIND_HOOK`, `set_unwind_hook`, `take_unwind_hook`, `invoke_unwind_hook`, modified `cleanup()` and `!can_unwind` path |
| `library/std/src/rt.rs` | Added `__rust_invoke_unwind_hook` for panic_abort callback |
| `library/panic_abort/src/lib.rs` | Call `__rust_invoke_unwind_hook` before aborting |
| `tests/ui/panics/unwind-completion-hook-*.rs` | UI tests for the feature |
