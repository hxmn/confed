//! Ctrl-C, asked for and honoured.
//!
//! A process killed mid-write can leave a page file and the base it was
//! written from out of step — a file newer than what `.state.db` says it came
//! from, which reads as a local edit nobody made. So the binary catches the
//! first Ctrl-C and only raises this flag, and the engine looks at it between
//! pages: the page in hand is finished and recorded, nothing after it is
//! started, and the outcome — what was done — comes back marked
//! `interrupted`, for the binary to exit 130 with.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

static PROCESS: LazyLock<Interrupt> = LazyLock::new(Interrupt::default);

/// A request to stop, shared by whoever asks for it and whoever honours it.
#[derive(Clone, Debug, Default)]
pub struct Interrupt(Arc<AtomicBool>);

impl Interrupt {
    /// The one Ctrl-C raises, which every engine honours unless it is given another.
    #[must_use]
    pub fn of_process() -> Self {
        PROCESS.clone()
    }

    /// Ask whatever is running to stop at the next page boundary.
    pub fn request(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Whether a stop has been asked for.
    #[must_use]
    pub fn requested(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Forget an earlier request: for a long-lived process (the TUI) that has
    /// honoured one and goes on.
    pub fn clear(&self) {
        self.0.store(false, Ordering::SeqCst);
    }
}
