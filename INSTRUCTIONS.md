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

panic::set_unwind_hook(Box::new(|info| {
    println!("Unwinding complete!");
    println!("Was caught by catch_unwind: {}", info.was_caught());

    // Access the panic payload
    if let Some(msg) = info.payload().downcast_ref::<&str>() {
        println!("Panic message: {}", msg);
    }
}));
```

### `take_unwind_hook`

Unregisters the current hook and returns it:

```rust
let old_hook = panic::take_unwind_hook();
```

### `UnwindCompletionInfo`

The struct passed to the hook:

| Method | Returns | Description |
|--------|---------|-------------|
| `payload()` | `&(dyn Any + Send)` | The panic payload |
| `was_caught()` | `bool` | `true` if caught by `catch_unwind`, `false` if uncaught |

## Example: FFI Handoff

The primary use case - hand control to an FFI function after Rust cleanup:

```rust
#![feature(unwind_completion_hook)]
use std::panic;

extern "C" {
    fn ffi_take_control() -> !;
}

fn main() {
    panic::set_unwind_hook(Box::new(|_info| {
        // All Rust destructors have run at this point
        // Safe to hand off to FFI
        unsafe { ffi_take_control(); }
    }));

    // Your code here...
    panic!("trigger cleanup and FFI handoff");
}
```

## Example: Logging

```rust
#![feature(unwind_completion_hook)]
use std::panic;
use std::sync::atomic::{AtomicUsize, Ordering};

static UNWIND_COUNT: AtomicUsize = AtomicUsize::new(0);

fn main() {
    panic::set_unwind_hook(Box::new(|info| {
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
| Uncaught panic (thread terminates) | Yes (after unwinding) | `true` |
| `panic = "abort"` mode | Yes (before abort) | `false` |
| `panic = "immediate-abort"` mode | Yes (before abort) | `false` |
| `!can_unwind` (e.g., extern "C" panic) | Yes (before abort) | `false` |
| Hook itself panics | Process aborts (double panic) | N/A |
| Hook never returns (`-> !`) | Program continues in hook | N/A |

**Note:** `was_caught()` returns `true` when unwinding completed normally (caught by `catch_unwind`),
and `false` when the panic will abort the process. In abort mode, destructors do NOT run before the hook.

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
