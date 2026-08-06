# `unwind_completion_hook`

This feature provides an **unwind completion hook** that runs after a panic has finished
unwinding (i.e., after destructors have run), allowing code to run at the end of panic cleanup.

The hook is stored and passed as an `Arc` so the runtime can invoke it without holding a
lock: a diverging hook (e.g. an FFI handoff that never returns) does not block other
threads from replacing the hook.

`UnwindCompletionInfo::was_caught` reports whether the panic was recovered by a
user-level `catch_unwind` (`true`), or ended the thread's normal execution (`false`):
the unwind reached the root of a thread or of `main`, or the panic aborts without
unwinding (`panic = "abort"`, non-unwinding panics), in which case destructors did not
run.

The hook fires exactly once per completed unwind: the runtime's internal
suspend-and-rethrow catches (`thread::scope` closure panics, TLS destructor cleanup)
are invisible to it, and the hook runs only where the unwind finally lands.

This feature currently has no tracking issue.

## Examples

```rust
#![feature(unwind_completion_hook)]

use std::panic;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

static CALLED: AtomicBool = AtomicBool::new(false);

fn main() {
    panic::set_unwind_hook(Arc::new(|info| {
        CALLED.store(true, Ordering::SeqCst);
        let _ = info.payload();
        let _ = info.was_caught(); // true: recovered by user catch_unwind
    }));

    let _ = panic::catch_unwind(|| panic!("boom"));
    assert!(CALLED.load(Ordering::SeqCst));

    let _ = panic::take_unwind_hook(); // -> Option<Arc<_>>
}
```
