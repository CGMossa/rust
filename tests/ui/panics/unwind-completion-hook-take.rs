//@ run-pass
//@ needs-unwind

#![feature(unwind_completion_hook)]

use std::panic;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

static CALL_COUNT: AtomicUsize = AtomicUsize::new(0);

fn main() {
    // Set up the unwind completion hook
    panic::set_unwind_hook(Arc::new(|_| {
        CALL_COUNT.fetch_add(1, Ordering::SeqCst);
    }));

    // First panic - hook should be called
    let _ = panic::catch_unwind(|| panic!("first"));
    assert_eq!(CALL_COUNT.load(Ordering::SeqCst), 1, "hook should be called once");

    // Take the hook (unregister it)
    let old_hook = panic::take_unwind_hook().expect("a custom hook was registered");

    // Second panic - hook should NOT be called (it was taken)
    let _ = panic::catch_unwind(|| panic!("second"));
    assert_eq!(CALL_COUNT.load(Ordering::SeqCst), 1, "hook should not be called after take");

    // Taking again yields None
    assert!(panic::take_unwind_hook().is_none());

    // Re-register the old hook
    panic::set_unwind_hook(old_hook);

    // Third panic - hook should be called again
    let _ = panic::catch_unwind(|| panic!("third"));
    assert_eq!(CALL_COUNT.load(Ordering::SeqCst), 2, "hook should be called after re-register");

    // Clean up
    let _ = panic::take_unwind_hook();
}
