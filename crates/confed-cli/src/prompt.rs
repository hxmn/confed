//! Interactive prompts, for when stdin is a terminal and neither `--json` nor
//! `--non-interactive` was given. They are written to stderr, so stdout stays
//! clean for piping.

use confed_core::config::{Prompter, ValueSpec};
use confed_core::error::{ConfedError, Result};
use std::io::{BufRead, Write};

/// Asks for a missing setting on the terminal, hiding what is typed for a secret.
pub struct TtyPrompter;

impl Prompter for TtyPrompter {
    fn prompt(&self, spec: &ValueSpec) -> Result<Option<String>> {
        if spec.secret {
            return read_secret(&format!("{} ({}): ", spec.name, spec.env)).map(Some);
        }
        read_line(&format!("{}: ", spec.name)).map(Some)
    }
}

/// Ask for one line, and return it without the spaces around it.
///
/// # Errors
///
/// `ConfedError::Io` when stdin cannot be read.
pub fn read_line(prompt: &str) -> Result<String> {
    let mut stderr = std::io::stderr();
    let _ = write!(stderr, "{prompt}");
    let _ = stderr.flush();

    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| ConfedError::io("reading from stdin", e))?;
    Ok(line.trim().to_string())
}

/// Ask for a secret without showing what is typed. From a pipe it is read as it
/// comes.
///
/// # Errors
///
/// `ConfedError::Usage` when the terminal cannot hide what is typed or the user
/// presses Ctrl-C, `ConfedError::Io` when reading fails.
pub fn read_secret(prompt: &str) -> Result<String> {
    let mut stderr = std::io::stderr();
    let _ = write!(stderr, "{prompt}");
    let _ = stderr.flush();

    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        let _ = writeln!(stderr);
        return read_line("");
    }
    // Echoed, the secret would stay in the scrollback (ADR-0021#d120)
    if crossterm::terminal::enable_raw_mode().is_err() {
        let _ = writeln!(stderr);
        return Err(ConfedError::usage_with_hint(
            "this terminal cannot hide what is typed, so the secret is not read from it",
            "pass it with --token, or set CONFED_TOKEN",
        ));
    }

    let mut secret = String::new();
    loop {
        match crossterm::event::read() {
            Ok(crossterm::event::Event::Key(key)) => {
                use crossterm::event::{KeyCode, KeyModifiers};
                if key.kind != crossterm::event::KeyEventKind::Press {
                    continue;
                }
                match key.code {
                    KeyCode::Enter => break,
                    KeyCode::Backspace => {
                        secret.pop();
                    }
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        let _ = crossterm::terminal::disable_raw_mode();
                        let _ = writeln!(stderr);
                        return Err(ConfedError::usage("cancelled"));
                    }
                    KeyCode::Char(c) => secret.push(c),
                    _ => {}
                }
            }
            Ok(_) => {}
            Err(e) => {
                let _ = crossterm::terminal::disable_raw_mode();
                return Err(ConfedError::io("reading from the terminal", e));
            }
        }
    }
    let _ = crossterm::terminal::disable_raw_mode();
    let _ = writeln!(stderr);
    Ok(secret)
}

/// Ask a yes/no question. `default_yes` is what an empty answer means; anything
/// but `y` or `yes` is a no.
///
/// # Errors
///
/// `ConfedError::Io` when stdin cannot be read.
pub fn confirm(question: &str, default_yes: bool) -> Result<bool> {
    let suffix = if default_yes { "[Y/n]" } else { "[y/N]" };
    let answer = read_line(&format!("{question} {suffix} "))?;
    Ok(match answer.to_ascii_lowercase().as_str() {
        "" => default_yes,
        "y" | "yes" => true,
        _ => false,
    })
}

/// Let the user pick one of `options` by number, asking until the answer is one
/// of them. Returns its index.
///
/// # Errors
///
/// `ConfedError::Io` when stdin cannot be read.
pub fn select(prompt: &str, options: &[String]) -> Result<usize> {
    let mut stderr = std::io::stderr();
    let _ = writeln!(stderr, "{prompt}");
    for (i, option) in options.iter().enumerate() {
        let _ = writeln!(stderr, "  {:>3}. {option}", i + 1);
    }
    loop {
        let answer = read_line("Choose a number: ")?;
        match answer.parse::<usize>() {
            Ok(n) if n >= 1 && n <= options.len() => return Ok(n - 1),
            _ => {
                let _ = writeln!(stderr, "Enter a number between 1 and {}.", options.len());
            }
        }
    }
}
