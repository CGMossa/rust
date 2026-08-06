//@ run-pass
//@ needs-unwind

#![feature(unwind_completion_hook)]

use std::panic;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

static HOOK_CALLED: AtomicBool = AtomicBool::new(false);
static WAS_CAUGHT: AtomicBool = AtomicBool::new(false);
static CALL_COUNT: AtomicUsize = AtomicUsize::new(0);

fn main() {
    // Set up the unwind completion hook
    panic::set_unwind_hook(Arc::new(|info| {
        HOOK_CALLED.store(true, Ordering::SeqCst);
        WAS_CAUGHT.store(info.was_caught(), Ordering::SeqCst);
        CALL_COUNT.fetch_add(1, Ordering::SeqCst);
    }));

    // Trigger a panic that gets caught
    let result = panic::catch_unwind(|| {
        panic!("test panic");
    });

    // Verify panic was caught
    assert!(result.is_err());

    // Verify hook was called exactly once
    assert!(HOOK_CALLED.load(Ordering::SeqCst), "hook should have been called");
    assert_eq!(CALL_COUNT.load(Ordering::SeqCst), 1, "hook should be called exactly once");

    // Verify was_caught() returned true (panic was caught by catch_unwind)
    assert!(WAS_CAUGHT.load(Ordering::SeqCst), "was_caught() should return true");

    // Clean up
    let _ = panic::take_unwind_hook();
}
