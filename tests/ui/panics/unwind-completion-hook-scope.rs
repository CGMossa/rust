//@ run-pass
//@ needs-unwind
//@ needs-threads

// std::thread::scope's internal catch is a suspend-and-rethrow: it must be
// invisible to the unwind completion hook. The hook fires only where the
// unwind finally lands (a user catch or a thread root).

#![feature(unwind_completion_hook)]

use std::panic;
use std::sync::{Arc, Mutex};
use std::thread;

static SEQ: Mutex<Vec<bool>> = Mutex::new(Vec::new());

fn main() {
    panic::set_unwind_hook(Arc::new(|info| {
        SEQ.lock().unwrap().push(info.was_caught());
    }));

    // The scope closure panics: the scope's internal catch suspends the
    // unwind *without* firing the hook, joins remaining threads, re-throws;
    // the user-level catch then recovers it — one firing, `true`.
    let r = panic::catch_unwind(|| {
        thread::scope(|s| {
            s.spawn(|| 40 + 2).join().unwrap();
            panic!("closure panic");
        })
    });
    assert!(r.is_err());
    assert_eq!(SEQ.lock().unwrap().as_slice(), &[true]);

    SEQ.lock().unwrap().clear();

    // A scoped thread panics: its thread root reports false (on that
    // thread, before the scope observes it); the scope then raises a fresh
    // "a scoped thread panicked" panic, which the user-level catch recovers
    // (true).
    let r = panic::catch_unwind(|| {
        thread::scope(|s| {
            s.spawn(|| panic!("scoped thread death"));
        })
    });
    assert!(r.is_err());
    assert_eq!(SEQ.lock().unwrap().as_slice(), &[false, true]);

    let _ = panic::take_unwind_hook();
}
