//@ run-pass
//@ needs-unwind

#![feature(unwind_completion_hook)]

use std::panic;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

static PAYLOAD_OK: AtomicBool = AtomicBool::new(false);

fn main() {
    // Set up the unwind completion hook to check payload
    panic::set_unwind_hook(Arc::new(|info| {
        // Check that we can access the payload
        if let Some(msg) = info.payload().downcast_ref::<&str>() {
            if *msg == "test message" {
                PAYLOAD_OK.store(true, Ordering::SeqCst);
            }
        }
    }));

    // Trigger a panic with a specific message
    let _ = panic::catch_unwind(|| {
        panic!("test message");
    });

    // Verify the payload was accessible and correct
    assert!(PAYLOAD_OK.load(Ordering::SeqCst), "hook should have received correct payload");

    // Clean up
    let _ = panic::take_unwind_hook();
}
