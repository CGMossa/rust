//@ run-pass
//@ needs-unwind
//@ needs-threads

// A panic that unwinds out of a spawned thread fires the hook on that thread
// with `was_caught() == false` (the thread's root catch is not a user-level
// recovery, even though the payload is still delivered to `join()`), while a
// user `catch_unwind` inside a thread reports `true`.

#![feature(unwind_completion_hook)]

use std::panic;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;

static CALL_COUNT: AtomicUsize = AtomicUsize::new(0);
static LAST_WAS_CAUGHT: AtomicBool = AtomicBool::new(true);

fn main() {
    panic::set_unwind_hook(Arc::new(|info| {
        CALL_COUNT.fetch_add(1, Ordering::SeqCst);
        LAST_WAS_CAUGHT.store(info.was_caught(), Ordering::SeqCst);
    }));

    // Panic unwinds out of the spawned thread: hook fires once on that
    // thread, with was_caught == false; join still receives the payload.
    let result = thread::spawn(|| panic!("thread death")).join();
    assert!(result.is_err(), "join should deliver the payload");
    assert_eq!(CALL_COUNT.load(Ordering::SeqCst), 1, "hook fires once for the thread root");
    assert!(!LAST_WAS_CAUGHT.load(Ordering::SeqCst), "thread-root catch is not a user recovery");

    // A user-level catch inside a spawned thread reports true, and the
    // thread then ends normally (no second, thread-root invocation).
    thread::spawn(|| {
        let _ = panic::catch_unwind(|| panic!("recovered"));
    })
    .join()
    .unwrap();
    assert_eq!(CALL_COUNT.load(Ordering::SeqCst), 2, "only the user catch fires the hook");
    assert!(LAST_WAS_CAUGHT.load(Ordering::SeqCst), "user catch_unwind reports true");

    let _ = panic::take_unwind_hook();
}
