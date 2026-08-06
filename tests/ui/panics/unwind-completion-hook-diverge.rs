//@ run-pass
//@ needs-unwind

// Test that an unwind hook that never returns takes control of the program.

#![feature(unwind_completion_hook)]

use std::panic;
use std::sync::Arc;
use std::process::exit;

fn main() {
    // Set up a hook that diverges (never returns)
    panic::set_unwind_hook(Arc::new(|info| {
        // Verify we got the right payload
        if let Some(msg) = info.payload().downcast_ref::<&str>() {
            if *msg == "trigger diverge" {
                // Exit successfully - this proves the hook took control
                exit(0);
            }
        }
        // If we got here with wrong payload, exit with error
        exit(1);
    }));

    // This panic triggers the hook, which exits the process
    // The code below should never run
    let _ = panic::catch_unwind(|| {
        panic!("trigger diverge");
    });

    // If we reach here, the hook didn't diverge properly
    exit(2);
}
