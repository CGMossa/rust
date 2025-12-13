# Plan: Add Unwinding Completion Hook to Rust

## Overview

Add a global hook that runs **after** all Rust cleanup (drops) during panic unwinding completes. The hook allows an FFI function to take control of the program after Rust has properly deallocated its resources.

## Use Case

Run an FFI function that never returns (`-> !`) at the end of unwinding, so that:
1. Rust properly deallocates all resources (no memory leaks)
2. The FFI function takes control of the program

## Implementation Steps

### Step 1: Add `UnwindCompletionInfo` struct in `library/std/src/panic.rs`

Add after line ~47 (after `PanicHookInfo`):

```rust
/// A struct providing information about a completed unwind operation.
///
/// This is passed to hooks registered with [`set_unwind_hook`].
#[unstable(feature = "unwind_completion_hook", issue = "none")]
#[non_exhaustive]
#[derive(Debug)]
pub struct UnwindCompletionInfo<'a> {
    payload: &'a (dyn Any + Send),
    was_caught: bool,
}

impl<'a> UnwindCompletionInfo<'a> {
    #[inline]
    pub(crate) fn new(payload: &'a (dyn Any + Send), was_caught: bool) -> Self {
        UnwindCompletionInfo { payload, was_caught }
    }

    /// Returns the payload associated with the panic.
    #[must_use]
    #[inline]
    #[unstable(feature = "unwind_completion_hook", issue = "none")]
    pub fn payload(&self) -> &(dyn Any + Send) {
        self.payload
    }

    /// Returns whether the unwind was caught by `catch_unwind`.
    ///
    /// Returns `true` if caught, `false` if the panic reached thread termination.
    #[must_use]
    #[inline]
    #[unstable(feature = "unwind_completion_hook", issue = "none")]
    pub fn was_caught(&self) -> bool {
        self.was_caught
    }
}
```

### Step 2: Add hook storage in `library/std/src/panicking.rs`

Add after the existing `HOOK` static (around line 103):

```rust
enum UnwindHook {
    Default,
    Custom(Box<dyn Fn(&crate::panic::UnwindCompletionInfo<'_>) + 'static + Sync + Send>),
}

impl UnwindHook {
    fn into_box(self) -> Box<dyn Fn(&crate::panic::UnwindCompletionInfo<'_>) + 'static + Sync + Send> {
        match self {
            UnwindHook::Default => Box::new(|_| {}),
            UnwindHook::Custom(hook) => hook,
        }
    }
}

impl Default for UnwindHook {
    fn default() -> UnwindHook {
        UnwindHook::Default
    }
}

static UNWIND_HOOK: RwLock<UnwindHook> = RwLock::new(UnwindHook::Default);
```

### Step 3: Add `set_unwind_hook` and `take_unwind_hook` in `library/std/src/panicking.rs`

Add after `update_hook` function (around line 244):

```rust
/// Registers a hook to be called when unwinding completes.
///
/// The hook is invoked **after** all destructors have executed during unwinding,
/// just before `catch_unwind` returns or the thread terminates.
///
/// If the hook function diverges (never returns), it takes control of the program.
/// This is useful for handing off to an FFI function after Rust cleanup.
///
/// # Panics
///
/// Panics if called from a panicking thread.
#[unstable(feature = "unwind_completion_hook", issue = "none")]
pub fn set_unwind_hook(hook: Box<dyn Fn(&crate::panic::UnwindCompletionInfo<'_>) + 'static + Sync + Send>) {
    if thread::panicking() {
        panic!("cannot modify the unwind hook from a panicking thread");
    }

    let new = UnwindHook::Custom(hook);
    let mut hook = UNWIND_HOOK.write().unwrap_or_else(PoisonError::into_inner);
    let old = mem::replace(&mut *hook, new);
    drop(hook);
    drop(old);
}

/// Unregisters the current unwind completion hook, returning it.
#[must_use]
#[unstable(feature = "unwind_completion_hook", issue = "none")]
pub fn take_unwind_hook() -> Box<dyn Fn(&crate::panic::UnwindCompletionInfo<'_>) + 'static + Sync + Send> {
    if thread::panicking() {
        panic!("cannot modify the unwind hook from a panicking thread");
    }

    let mut hook = UNWIND_HOOK.write().unwrap_or_else(PoisonError::into_inner);
    let old_hook = mem::take(&mut *hook);
    drop(hook);

    old_hook.into_box()
}
```

### Step 4: Add `invoke_unwind_hook` helper in `library/std/src/panicking.rs`

Add near the hook functions:

```rust
/// Invokes the unwind completion hook if one is registered.
/// This runs after all cleanup has completed.
pub(crate) fn invoke_unwind_hook(payload: &(dyn Any + Send), was_caught: bool) {
    let hook = UNWIND_HOOK.read().unwrap_or_else(PoisonError::into_inner);
    match *hook {
        UnwindHook::Default => {}
        UnwindHook::Custom(ref f) => {
            let info = crate::panic::UnwindCompletionInfo::new(payload, was_caught);
            f(&info);
        }
    }
}
```

### Step 5: Modify `cleanup()` in `library/std/src/panicking.rs`

Change the `cleanup` function (lines 566-574) to call the hook:

```rust
#[cold]
#[optimize(size)]
unsafe fn cleanup(payload: *mut u8) -> Box<dyn Any + Send + 'static> {
    let obj = unsafe { Box::from_raw(__rust_panic_cleanup(payload)) };
    panic_count::decrease();

    // Invoke unwind completion hook AFTER all cleanup
    invoke_unwind_hook(&*obj, true /* was_caught */);

    obj
}
```

### Step 6: Modify `lang_start_internal` in `library/std/src/rt.rs`

Modify the uncaught panic handling (lines 175-184) to call the hook:

```rust
let ret_code = panic::catch_unwind(main).unwrap_or_else(move |payload| {
    // Invoke unwind hook for uncaught panics (was_caught = false)
    crate::panicking::invoke_unwind_hook(&*payload, false);

    // Carefully dispose of the panic payload.
    let payload = panic::AssertUnwindSafe(payload);
    panic::catch_unwind(move || drop({ payload }.0)).unwrap_or_else(move |e| {
        mem::forget(e);
        rtabort!("drop of the panic payload panicked");
    });
    // Return error code for panicking programs.
    101
});
```

### Step 7: Re-export from `library/std/src/panic.rs`

Add re-exports after the existing ones:

```rust
#[unstable(feature = "unwind_completion_hook", issue = "none")]
pub use crate::panicking::{set_unwind_hook, take_unwind_hook};
```

### Step 8: Add feature gate

In `library/std/src/lib.rs`, ensure the feature is declared (if not auto-derived).

## Files to Modify

| File | Changes |
|------|---------|
| `library/std/src/panic.rs` | Add `UnwindCompletionInfo` struct, re-export hook functions |
| `library/std/src/panicking.rs` | Add `UNWIND_HOOK`, `UnwindHook` enum, `set_unwind_hook`, `take_unwind_hook`, `invoke_unwind_hook`, modify `cleanup()` |
| `library/std/src/rt.rs` | Call `invoke_unwind_hook` for uncaught panics |

## Edge Cases

| Scenario | Behavior |
|----------|----------|
| Hook panics | Will cause double-panic → abort |
| Hook never returns (`-> !`) | Program continues in FFI, never returns to Rust |
| `panic=abort` mode | Hook never called (no unwinding occurs) |
| No hook registered | No-op (default behavior) |
| Multiple threads panic | Each thread's unwind calls the hook independently |

## Example Usage

```rust
#![feature(unwind_completion_hook)]
use std::panic;

extern "C" {
    fn take_control() -> !;
}

fn main() {
    panic::set_unwind_hook(Box::new(|info| {
        println!("Rust cleanup complete, handing off to FFI...");
        // All Rust resources have been dropped at this point
        unsafe { take_control(); }
    }));

    panic!("trigger unwind");
}
```

## Testing

Add tests in `library/std/src/panic/tests.rs` or a new test file:

```rust
#[test]
fn test_unwind_hook_called_on_catch() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static CALLED: AtomicBool = AtomicBool::new(false);

    panic::set_unwind_hook(Box::new(|info| {
        assert!(info.was_caught());
        CALLED.store(true, Ordering::SeqCst);
    }));

    let _ = panic::catch_unwind(|| panic!("test"));

    assert!(CALLED.load(Ordering::SeqCst));
    let _ = panic::take_unwind_hook();
}
```
