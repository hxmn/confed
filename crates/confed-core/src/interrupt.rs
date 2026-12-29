//! Ctrl-C, asked for and honoured.
//!
//! The binary raises this flag on the first Ctrl-C and the engine checks it between
//! pages, so the page in hand is finished and recorded before a run stops.

use std::sync::atomic::{AtomicBool, Ordering};

static REQUESTED: AtomicBool = AtomicBool::new(false);

/// Ask whatever is running to stop at the next page boundary.
pub fn request() {
    REQUESTED.store(true, Ordering::SeqCst);
}

/// Whether a stop has been asked for.
pub fn requested() -> bool {
    REQUESTED.load(Ordering::SeqCst)
}

/// Forget an earlier request: for a long-lived process, such as the TUI, that has
/// honoured one and goes on.
pub fn clear() {
    REQUESTED.store(false, Ordering::SeqCst);
}
