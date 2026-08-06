//@ run-pass
//@ compile-flags: -Cpanic=abort
//@ no-prefer-dynamic
//@ needs-subprocess

#![feature(unwind_completion_hook)]

use std::env;
use std::panic;
use std::sync::Arc;
use std::process::{Command, Stdio};

fn main() {
    let args: Vec<String> = env::args().collect();

    if args.len() > 1 && args[1] == "child" {
        // Child process: set up hook and panic
        panic::set_unwind_hook(Arc::new(|info| {
            // In abort mode, was_caught() should be false
            if info.was_caught() {
                eprintln!("HOOK_ERROR: was_caught() returned true in abort mode");
            } else {
                eprintln!("HOOK_OK: was_caught() returned false");
            }
            eprintln!("HOOK_CALLED");
        }));

        panic!("test panic in abort mode");
    }

    // Parent process: spawn child and check output
    let child = Command::new(&args[0])
        .arg("child")
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn child");

    let output = child.wait_with_output().expect("failed to wait for child");

    // Process should have aborted (not exited normally)
    assert!(!output.status.success(), "child should have aborted");

    // Check stderr for hook output
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("HOOK_CALLED"), "hook should have been called before abort");
    assert!(stderr.contains("HOOK_OK"), "was_caught() should return false in abort mode");
    assert!(!stderr.contains("HOOK_ERROR"), "was_caught() returned wrong value");
}
