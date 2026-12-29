//! Terminal progress display.
//!
//! [`TerminalProgress`] is for people watching a terminal, [`JsonlProgress`]
//! for scripts. Both write to stderr, so stdout stays parseable.

use confed_core::progress::Progress;
use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const RETURN_AND_CLEAR: &str = "\r\x1b[K";

const REDRAW_INTERVAL: Duration = Duration::from_millis(80);

/// Progress as one line on the terminal, rewritten in place.
pub struct TerminalProgress {
    stage: Mutex<String>,
    last_detail: Mutex<String>,
    total: AtomicUsize,
    done: AtomicUsize,
    has_total: AtomicUsize,
    last_draw: Mutex<Option<Instant>>,
    width: usize,
}

impl TerminalProgress {
    /// A display as wide as the terminal, with nothing drawn yet.
    #[must_use]
    pub fn new() -> Self {
        Self {
            stage: Mutex::new(String::new()),
            last_detail: Mutex::new(String::new()),
            total: AtomicUsize::new(0),
            done: AtomicUsize::new(0),
            has_total: AtomicUsize::new(0),
            last_draw: Mutex::new(None),
            width: terminal_width(),
        }
    }

    /// Whether somebody is watching: stderr is a terminal, and none of
    /// `--silent`, `--quiet` and `--json` was given.
    #[must_use]
    pub fn should_show(silent: bool, quiet: bool, json: bool) -> bool {
        !silent && !quiet && !json && std::io::stderr().is_terminal()
    }

    fn draw(&self, force: bool) {
        {
            let mut last = lock(&self.last_draw);
            if !force && last.is_some_and(|at| at.elapsed() < REDRAW_INTERVAL) {
                return;
            }
            *last = Some(Instant::now());
        }

        write_line(&render_line(
            &lock(&self.stage).clone(),
            self.done.load(Ordering::Relaxed),
            (self.has_total.load(Ordering::Relaxed) == 1)
                .then(|| self.total.load(Ordering::Relaxed)),
            &lock(&self.last_detail).clone(),
            self.width,
        ));
    }
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

fn millis(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
}

fn render_line(
    stage: &str,
    done: usize,
    total: Option<usize>,
    detail: &str,
    width: usize,
) -> String {
    let counter = match total {
        Some(total) => format!("{done}/{total}"),
        None => done.to_string(),
    };
    let mut line = format!("{stage} {counter}");
    if !detail.is_empty() {
        line.push_str("  ");
        line.push_str(detail);
    }
    truncate(&line, width)
}

fn write_line(line: &str) {
    let mut stderr = std::io::stderr();
    let _ = write!(stderr, "{RETURN_AND_CLEAR}{line}");
    let _ = stderr.flush();
}

fn clear_line() {
    let mut stderr = std::io::stderr();
    let _ = write!(stderr, "{RETURN_AND_CLEAR}");
    let _ = stderr.flush();
}

fn truncate(line: &str, width: usize) -> String {
    if width == 0 || line.chars().count() <= width {
        return line.to_string();
    }
    let keep = width.saturating_sub(1);
    line.chars().take(keep).collect::<String>() + "…"
}

fn terminal_width() -> usize {
    crossterm::terminal::size().map_or(80, |(cols, _)| usize::from(cols))
}

impl Progress for TerminalProgress {
    fn stage(&self, name: &str, total: Option<usize>) {
        *lock(&self.stage) = name.to_string();
        lock(&self.last_detail).clear();
        self.done.store(0, Ordering::Relaxed);
        self.total.store(total.unwrap_or(0), Ordering::Relaxed);
        self.has_total
            .store(usize::from(total.is_some()), Ordering::Relaxed);
        self.draw(true);
    }

    fn item(&self, detail: &str) {
        self.done.fetch_add(1, Ordering::Relaxed);
        *lock(&self.last_detail) = detail.to_string();
        self.draw(false);
    }

    fn finish(&self) {
        clear_line();
    }
}

/// Progress for scripts: one JSON object per line on stderr, for `--progress
/// jsonl`. Each stage is a `stage` event when it starts and a `stage_done` event,
/// with its time and item count, when it ends; between them `progress` events come
/// at most once a second.
pub struct JsonlProgress {
    space: Option<String>,
    started: Instant,
    current: Mutex<Option<StageClock>>,
}

struct StageClock {
    name: String,
    total: Option<usize>,
    done: usize,
    started: Instant,
    last_line: Instant,
}

const JSONL_INTERVAL: Duration = Duration::from_secs(1);

impl JsonlProgress {
    /// Progress of work in `space`, whose key every event carries; `None` for
    /// work in no one space.
    #[must_use]
    pub fn new(space: Option<String>) -> Self {
        Self {
            space,
            started: Instant::now(),
            current: Mutex::new(None),
        }
    }

    fn line(&self, mut event: serde_json::Value) {
        event["space"] = serde_json::json!(self.space);
        event["elapsed_ms"] = serde_json::json!(millis(self.started.elapsed()));
        let mut stderr = std::io::stderr().lock();
        let _ = writeln!(stderr, "{event}");
    }

    fn close(&self, stage: &StageClock) {
        self.line(serde_json::json!({
            "event": "stage_done",
            "stage": stage.name,
            "done": stage.done,
            "total": stage.total,
            "stage_ms": millis(stage.started.elapsed()),
        }));
    }
}

impl Progress for JsonlProgress {
    fn stage(&self, name: &str, total: Option<usize>) {
        let mut current = lock(&self.current);
        if let Some(previous) = current.take() {
            self.close(&previous);
        }
        self.line(serde_json::json!({ "event": "stage", "stage": name, "total": total }));
        let now = Instant::now();
        *current = Some(StageClock {
            name: name.to_string(),
            total,
            done: 0,
            started: now,
            last_line: now,
        });
    }

    fn item(&self, detail: &str) {
        let mut current = lock(&self.current);
        let Some(stage) = current.as_mut() else {
            return;
        };
        stage.done += 1;
        if stage.last_line.elapsed() < JSONL_INTERVAL {
            return;
        }
        stage.last_line = Instant::now();
        self.line(serde_json::json!({
            "event": "progress",
            "stage": stage.name,
            "done": stage.done,
            "total": stage.total,
            "item": detail,
        }));
    }

    fn finish(&self) {
        if let Some(stage) = lock(&self.current).take() {
            self.close(&stage);
        }
    }
}

impl Default for TerminalProgress {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_shown_only_when_someone_is_watching() {
        assert!(
            !TerminalProgress::should_show(true, false, false),
            "--silent"
        );
        assert!(
            !TerminalProgress::should_show(false, true, false),
            "--quiet"
        );
        assert!(!TerminalProgress::should_show(false, false, true), "--json");
        assert!(
            !TerminalProgress::should_show(false, false, false),
            "redirected stderr"
        );
    }

    #[test]
    fn jsonl_progress_counts_each_stage_to_its_end() {
        let progress = JsonlProgress::new(Some("DOCS".into()));
        progress.stage("Writing", Some(2));
        progress.item("One.md");
        progress.item("Two.md");
        assert_eq!(
            progress.current.lock().unwrap().as_ref().map(|s| s.done),
            Some(2)
        );
        progress.finish();
        assert!(progress.current.lock().unwrap().is_none());
    }

    #[test]
    fn long_lines_are_cut_to_the_terminal_width() {
        assert_eq!(truncate("short", 20), "short");
        assert_eq!(truncate("exactly ten", 11), "exactly ten");
        assert_eq!(truncate("a much longer line than fits", 10), "a much lo…");
        assert_eq!(
            truncate("anything", 0),
            "anything",
            "an unknown width does not truncate"
        );
    }

    #[test]
    fn truncation_respects_character_boundaries() {
        let line = "Añadir la lista de verificación de la primera semana";
        let cut = truncate(line, 12);
        assert_eq!(cut.chars().count(), 12);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn the_rendered_line_shows_the_stage_the_count_and_the_current_item() {
        assert_eq!(
            render_line("Writing", 12, Some(47), "Team Handbook/Onboarding.md", 80),
            "Writing 12/47  Team Handbook/Onboarding.md"
        );
    }

    #[test]
    fn a_stage_with_no_known_total_shows_a_bare_count() {
        assert_eq!(
            render_line("Listing pages", 0, None, "", 80),
            "Listing pages 0"
        );
        assert_eq!(
            render_line("Listing pages", 5, None, "", 80),
            "Listing pages 5"
        );
    }

    #[test]
    fn the_rendered_line_never_exceeds_the_terminal_width() {
        let line = render_line("Writing", 3, Some(9), &"deep/path/".repeat(20), 40);
        assert_eq!(line.chars().count(), 40);
    }

    #[test]
    fn counters_render_with_and_without_a_known_total() {
        let progress = TerminalProgress::new();

        progress.stage("Fetching", Some(3));
        assert_eq!(progress.total.load(Ordering::Relaxed), 3);
        assert_eq!(progress.has_total.load(Ordering::Relaxed), 1);

        progress.item("One.md");
        progress.item("Two.md");
        assert_eq!(progress.done.load(Ordering::Relaxed), 2);

        progress.stage("Listing pages", None);
        assert_eq!(progress.done.load(Ordering::Relaxed), 0);
        assert_eq!(progress.has_total.load(Ordering::Relaxed), 0);
    }
}
