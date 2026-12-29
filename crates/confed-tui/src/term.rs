use confed_core::error::{ConfedError, Result};
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use crossterm::{execute, ExecutableCommand};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io::{stdout, Stdout};
use std::sync::{Mutex, PoisonError};

pub type Tui = Terminal<CrosstermBackend<Stdout>>;

/// Restores the terminal on drop, whichever way the TUI exits.
pub struct TerminalGuard {
    restored: bool,
}

impl TerminalGuard {
    /// Enter raw mode and the alternate screen, and arm the panic hook.
    pub fn enter() -> Result<(Self, Tui)> {
        install_panic_hook(restore_terminal);

        enable_raw_mode().map_err(|e| ConfedError::io("switching the terminal to raw mode", e))?;
        // The mouse is left to the terminal's own selection and copy (ADR-0021#d165)
        execute!(stdout(), EnterAlternateScreen)
            .map_err(|e| ConfedError::io("entering the alternate screen", e))?;

        let terminal = Terminal::new(CrosstermBackend::new(stdout()))
            .map_err(|e| ConfedError::io("initializing the terminal", e))?;
        Ok((Self { restored: false }, terminal))
    }

    /// Put the terminal back. Safe to call more than once.
    pub fn restore(&mut self) {
        if !self.restored {
            self.restored = true;
            restore_terminal();
        }
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

fn restore_terminal() {
    // Raw mode first, so a failure below still leaves a usable shell (ADR-0021#d164)
    let _ = disable_raw_mode();
    let _ = stdout().execute(LeaveAlternateScreen);
    let _ = stdout().execute(crossterm::cursor::Show);
}

/// Call `restore` before the panic message when the calling thread, the UI's,
/// panics. What a panicking worker said is kept for [`take_worker_panic`].
pub fn install_panic_hook(restore: impl Fn() + Send + Sync + 'static) {
    let ui = std::thread::current().id();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // A worker's panic leaves the UI drawing, so its terminal stays as it is (ADR-0021#d164)
        if std::thread::current().id() == ui {
            restore();
            previous(info);
        } else {
            let payload = info.payload();
            let message = payload
                .downcast_ref::<&str>()
                .map(ToString::to_string)
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "a panic".to_string());
            *WORKER_PANIC.lock().unwrap_or_else(PoisonError::into_inner) = Some(message);
        }
    }));
}

static WORKER_PANIC: Mutex<Option<String>> = Mutex::new(None);

/// What the last worker thread that panicked said, once.
pub fn take_worker_panic() -> Option<String> {
    WORKER_PANIC
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[test]
    fn only_a_panic_of_the_ui_thread_restores_the_terminal() {
        let restored = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&restored);

        // The hook is process-wide, so both threads are tried in one test (ADR-0021#d164)
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        install_panic_hook(move || flag.store(true, Ordering::SeqCst));

        let outcome = std::panic::catch_unwind(|| panic!("simulated TUI panic"));
        assert!(outcome.is_err(), "the panic must still propagate");
        assert!(
            restored.load(Ordering::SeqCst),
            "the terminal must be restored first"
        );

        restored.store(false, Ordering::SeqCst);
        let worker = std::thread::spawn(|| panic!("simulated worker panic")).join();
        std::panic::set_hook(previous);
        assert!(worker.is_err());
        assert!(
            !restored.load(Ordering::SeqCst),
            "the UI's terminal is left alone"
        );
        assert_eq!(
            take_worker_panic().as_deref(),
            Some("simulated worker panic")
        );
        assert_eq!(take_worker_panic(), None, "reported once");
    }

    #[test]
    fn the_guard_restores_only_once() {
        let mut guard = TerminalGuard { restored: false };
        guard.restore();
        assert!(guard.restored);
        guard.restore();
    }
}
