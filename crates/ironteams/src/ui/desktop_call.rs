//! The desktop call window (docs/designs/desktop-call-window.md): a small window above other
//! apps while a call runs and the main window is out of sight. Slice 1 holds only the pure
//! rules; the window comes with slice 2.

// Nothing calls the rules until slice 2, which removes this attribute (an unfulfilled `expect`
// fails clippy, so it cannot be forgotten).
#[cfg_attr(not(test), expect(dead_code))]
mod state;
