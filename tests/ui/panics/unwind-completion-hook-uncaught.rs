//@ run-pass
//@ needs-unwind

// Test that a panic which is never caught by user code reports
// `was_caught() == false` to the unwind completion hook: the runtime's own
// catch at the root of `main` is not a user-level recovery.

#![feature(unwind_completion_hook)]

use std::panic;
use std::process::exit;
use std::sync::Arc;

fn main() {
    panic::set_unwind_hook(Arc::new(|info| {
        if !info.was_caught() {
            // Exit successfully: the thread-root catch was correctly
            // reported as "not recovered". If the hook returns instead, the
            // process exits with code 101 and the test fails.
            exit(0);
        }
    }));

    panic!("uncaught");
}
