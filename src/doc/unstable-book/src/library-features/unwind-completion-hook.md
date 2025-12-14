# `unwind_completion_hook`

This feature provides an **unwind completion hook** that runs after a panic has finished
unwinding (i.e., after destructors have run), allowing code to run at the end of panic cleanup.

This feature currently has no tracking issue.

## Examples

```rust
#![feature(unwind_completion_hook)]

use std::panic;
use std::sync::atomic::{AtomicBool, Ordering};

static CALLED: AtomicBool = AtomicBool::new(false);

fn main() {
    panic::set_unwind_hook(Box::new(|info| {
        CALLED.store(true, Ordering::SeqCst);
        let _ = info.payload();
        let _ = info.was_caught();
    }));

    let _ = panic::catch_unwind(|| panic!("boom"));
    assert!(CALLED.load(Ordering::SeqCst));
}
```
