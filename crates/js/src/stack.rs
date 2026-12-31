//! How much of the thread's stack is in use.
//!
//! Main threads of Windows and iOS and those of Java have 1 MB, and going over that ends the
//! whole application. So everything that calls itself asks here, and scripts get an exception.

use std::cell::Cell;

/// What this crate uses at most. The rest is for the application and for what does not ask.
const MOST: usize = 600 << 10;

thread_local! {
    /// The highest address that has been seen; stacks grow downwards.
    static TOP: Cell<usize> = const { Cell::new(0) };
}

/// Whether nothing should call itself any deeper.
#[inline(never)]
pub fn is_low() -> bool {
    let here = 0u8;
    let here = std::ptr::from_ref(std::hint::black_box(&here)).addr();
    let top = TOP.get();
    if here > top {
        TOP.set(here);
        return false;
    }
    top - here > MOST
}
