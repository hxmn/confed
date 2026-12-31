//! Output: a stable JSON envelope for agents, readable text for people.
//!
//! Every command produces the same envelope shape under `--json`, versioned by
//! `confed.schema`, so scripts can rely on it across releases.

use confed_api::ApiError;
use confed_core::error::with_causes;
use confed_core::{ConfedError, ExitCode};
use serde::Serialize;
use serde_json::{json, Value};
use std::io::Write;

/// Bumped only when the envelope or a command's `result` shape changes
/// incompatibly. Additive fields are not breaking.
pub const JSON_SCHEMA_VERSION: u32 = 2;

/// What a command produced.
#[derive(Debug)]
pub struct Output {
    /// The JSON payload.
    pub result: Value,
    /// Human-readable rendering, already formatted.
    pub human: String,
    /// The exit code of the process.
    pub exit: ExitCode,
    /// What the user should know although the command went on.
    pub warnings: Vec<String>,
    /// Failures that did not stop the command: the spaces an instance
    /// command could not do, each one entry, alongside what it did do.
    pub errors: Vec<ErrorEntry>,
}

impl Output {
    /// A successful result, with its JSON and its text for a person.
    pub fn new(result: Value, human: impl Into<String>) -> Self {
        Self {
            result,
            human: human.into(),
            exit: ExitCode::Ok,
            warnings: Vec::new(),
            errors: Vec::new(),
        }
    }

    /// The same output with these errors.
    #[must_use]
    pub fn with_errors(mut self, errors: Vec<ErrorEntry>) -> Self {
        self.errors = errors;
        self
    }

    /// What a `--push` shortcut's push did not do, as `confed push` reports
    /// it: each failure an error and exit 8, each page or file held back an
    /// error and exit 4. A shortcut that exits 0 over a refused request reads
    /// as done.
    #[must_use]
    pub fn with_push_outcome(mut self, outcome: &confed_core::sync::PushOutcome) -> Self {
        for failed in &outcome.failed {
            let what = if failed.title.is_empty() {
                &failed.page_id
            } else {
                &failed.title
            };
            self.errors.push(ErrorEntry {
                code: ExitCode::Partial.name(),
                kind: None,
                message: format!("{what}: {}", failed.error),
                hint: None,
            });
        }
        for skipped in &outcome.skipped {
            self.errors.push(ErrorEntry {
                code: ExitCode::Conflict.name(),
                kind: None,
                message: format!("{}: {}", skipped.path, skipped.reason),
                hint: None,
            });
        }
        if !outcome.failed.is_empty() {
            self.exit = ExitCode::Partial;
        } else if !outcome.skipped.is_empty() && self.exit == ExitCode::Ok {
            self.exit = ExitCode::Conflict;
        }
        self
    }

    /// The same output with another exit code.
    #[must_use]
    pub fn with_exit(mut self, exit: ExitCode) -> Self {
        self.exit = exit;
        self
    }

    /// The same output with one more warning.
    #[must_use]
    pub fn warn(mut self, warning: impl Into<String>) -> Self {
        self.warnings.push(warning.into());
        self
    }

    /// The same output with more warnings.
    #[must_use]
    pub fn warn_all(mut self, warnings: impl IntoIterator<Item = String>) -> Self {
        self.warnings.extend(warnings);
        self
    }

    /// Serialize a command result struct into the envelope's `result`.
    pub fn from_result<T: Serialize>(result: &T, human: impl Into<String>) -> Self {
        Self::new(
            serde_json::to_value(result).unwrap_or_else(|_| json!({})),
            human,
        )
    }
}

/// One entry of `errors` in the JSON output.
#[derive(Clone, Debug, Serialize)]
pub struct ErrorEntry {
    /// The name of the exit code, such as `NOT_FOUND`.
    pub code: &'static str,
    /// What was refused, when confed names it (`key_taken`, `no_permission`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<&'static str>,
    /// What went wrong, for a person.
    pub message: String,
    /// What to do about it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl ErrorEntry {
    /// The entry for a typed error.
    #[must_use]
    pub fn from_error(error: &ConfedError) -> Self {
        Self {
            code: error.code(),
            kind: error.kind(),
            message: with_causes(error),
            hint: error.hint().map(str::to_string),
        }
    }

    /// The same failure, said of one space.
    #[must_use]
    pub fn in_space(mut self, space: &str) -> Self {
        self.message = format!("{space}: {}", self.message);
        self
    }
}

/// Write to stdout, and stop quietly when nobody reads any more: a closed
/// pipe (`confed … | head`) ends the output, not the process with a panic.
fn print(text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{text}").and_then(|()| out.flush());
}

/// Print a successful command's output in the requested format; with
/// `select`, only that part of the envelope (see [`select`]).
pub fn emit(
    command: &str,
    output: &Output,
    json_mode: bool,
    select: Option<&str>,
    duration_ms: u128,
) {
    if json_mode {
        let envelope = json!({
            "confed": {
                "schema": JSON_SCHEMA_VERSION,
                "version": env!("CARGO_PKG_VERSION"),
                "command": command,
                "ok": output.exit == ExitCode::Ok || output.exit == ExitCode::Differences,
                "exit_code": output.exit.as_i32(),
                "duration_ms": duration_ms,
            },
            "result": output.result,
            "errors": output.errors,
            "warnings": output.warnings,
        });
        let shown = match select {
            Some(path) => self::select(&envelope, path),
            None => envelope,
        };
        print(&serde_json::to_string_pretty(&shown).unwrap_or_default());
        return;
    }

    if !output.human.is_empty() {
        print(&terminal_safe(output.human.trim_end()));
    }
    let mut stderr = std::io::stderr();
    for warning in &output.warnings {
        let _ = writeln!(stderr, "warning: {}", terminal_safe(warning));
    }
    for error in &output.errors {
        let _ = writeln!(stderr, "error: {}", terminal_safe(&error.message));
        if let Some(hint) = &error.hint {
            let _ = writeln!(stderr, "hint: {}", terminal_safe(hint));
        }
    }
}

/// What a command handler's error comes to: the exit code, and the entry that
/// says it.
#[derive(Clone, Debug)]
pub struct Failure {
    /// The exit code the process ends with.
    pub exit: ExitCode,
    /// The entry of `errors`; its message names every cause.
    pub entry: ErrorEntry,
}

impl Failure {
    /// Classify a handler's error by the [`ConfedError`] in its chain. An
    /// [`ApiError`] that reached the handler directly counts as the
    /// [`ConfedError`] it maps to; anything else is an unclassified failure.
    /// The contexts put around it stay in front of its message (ADR-0013#d277).
    #[must_use]
    pub fn of(error: anyhow::Error) -> Self {
        let typed = |cause: &(dyn std::error::Error + 'static)| {
            cause.is::<ConfedError>() || cause.is::<ApiError>()
        };
        let Some(depth) = error.chain().position(typed) else {
            return Self {
                exit: ExitCode::Error,
                entry: ErrorEntry {
                    code: ExitCode::Error.name(),
                    kind: None,
                    message: format!("{error:#}"),
                    hint: None,
                },
            };
        };
        let contexts: Vec<String> = error
            .chain()
            .take(depth)
            .map(|c| format!("{c}: "))
            .collect();
        let error = match error.downcast::<ConfedError>() {
            Ok(error) => error,
            Err(error) => match error.downcast::<ApiError>() {
                Ok(error) => ConfedError::from(error),
                Err(error) => ConfedError::Other(format!("{error:#}")),
            },
        };
        let mut entry = ErrorEntry::from_error(&error);
        entry.message.insert_str(0, &contexts.concat());
        Self {
            exit: error.exit_code(),
            entry,
        }
    }
}

impl From<ConfedError> for Failure {
    fn from(error: ConfedError) -> Self {
        Self {
            exit: error.exit_code(),
            entry: ErrorEntry::from_error(&error),
        }
    }
}

/// Print a failed command in the requested format.
pub fn emit_error(command: &str, failure: &Failure, json_mode: bool, duration_ms: u128) {
    emit_error_selected(command, failure, json_mode, None, duration_ms);
}

/// [`emit_error`], with `--select` applied to the error envelope as it is to
/// a success: `--select errors.0.message` reads the message of either.
pub fn emit_error_selected(
    command: &str,
    failure: &Failure,
    json_mode: bool,
    select: Option<&str>,
    duration_ms: u128,
) {
    let entry = &failure.entry;

    if json_mode {
        let envelope = json!({
            "confed": {
                "schema": JSON_SCHEMA_VERSION,
                "version": env!("CARGO_PKG_VERSION"),
                "command": command,
                "ok": false,
                "exit_code": failure.exit.as_i32(),
                "duration_ms": duration_ms,
            },
            "result": Value::Null,
            "errors": [entry],
            "warnings": Vec::<String>::new(),
        });
        let shown = match select {
            Some(path) => self::select(&envelope, path),
            None => envelope,
        };
        print(&serde_json::to_string_pretty(&shown).unwrap_or_default());
        return;
    }

    let mut stderr = std::io::stderr();
    let _ = writeln!(stderr, "error: {}", terminal_safe(&entry.message));
    if let Some(hint) = &entry.hint {
        let _ = writeln!(stderr, "hint: {}", terminal_safe(hint));
    }
}

/// `text` fit for a terminal: a title or comment from the server can hold
/// control characters — an escape sequence that clears the screen, a
/// bidirectional override that reverses what follows — and they are shown
/// escaped (`\u{1b}`), not obeyed. The colours confed itself writes (SGR
/// sequences, `ESC [ … m`), newlines and tabs pass. `--json` is not touched.
#[must_use]
pub fn terminal_safe(text: &str) -> std::borrow::Cow<'_, str> {
    let unsafe_char = |c: char| {
        (c.is_control() && c != '\n' && c != '\t')
            || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}')
    };
    if !text.chars().any(unsafe_char) {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '\u{1b}' {
            let rest = &text[i + 1..];
            if let Some(params) = rest.strip_prefix('[') {
                let len = params
                    .find(|c: char| !(c.is_ascii_digit() || c == ';'))
                    .unwrap_or(params.len());
                if params[len..].starts_with('m') {
                    out.push_str(&text[i..=(i + 2 + len)]);
                    for _ in 0..len + 2 {
                        chars.next();
                    }
                    continue;
                }
            }
        }
        if unsafe_char(c) {
            out.push_str(&c.escape_unicode().to_string());
        } else {
            out.push(c);
        }
    }
    std::borrow::Cow::Owned(out)
}

/// The part of an envelope `--select` names.
///
/// A path is dot-separated keys into `result` — or into the envelope when
/// it starts with `confed`, `result`, `errors` or `warnings`. A number
/// indexes an array; `*` takes every element of an array, or every entry of
/// an object, and applies the rest of the path to each: an array stays an
/// array and an object keeps its keys. `[field=value]` after a key (or after
/// `*`, or alone) does the same for the elements that match only:
/// `permissions[subject.name=writers].operation`. Several paths separated by
/// commas give an object keyed by path. What is not there is `null`.
#[must_use]
pub fn select(envelope: &Value, path: &str) -> Value {
    let one = |path: &str| {
        let Ok(segments) = parse_path(path) else {
            return Value::Null;
        };
        let top = segments.first().map(|s| s.key).unwrap_or_default();
        let root = if ["confed", "result", "errors", "warnings"].contains(&top) {
            envelope
        } else {
            &envelope["result"]
        };
        walk(root, &segments)
    };
    let parts = split_top(path, ',');
    if parts.len() > 1 {
        let mut out = serde_json::Map::new();
        for part in parts.iter().filter(|p| !p.trim().is_empty()) {
            out.insert(part.trim().to_string(), one(part));
        }
        Value::Object(out)
    } else {
        one(path)
    }
}

/// Whether `--select` can read `path`, said before the command runs: a
/// filter that is never closed or compares nothing is a mistake to report,
/// not a `null` to print after the work is done.
///
/// # Errors
///
/// Returns an error when the path does not parse.
pub fn check_select(path: &str) -> Result<(), String> {
    for part in split_top(path, ',') {
        parse_path(part)?;
    }
    Ok(())
}

/// One step of a path: a key (or `*`, or nothing), then the filters on what
/// it names.
struct Segment<'a> {
    key: &'a str,
    filters: Vec<Filter<'a>>,
}

/// `[field=value]` or `[field!=value]`: `field` is a dot path into each
/// element, `value` is compared as text.
struct Filter<'a> {
    field: Vec<&'a str>,
    value: &'a str,
    equal: bool,
}

impl Filter<'_> {
    fn matches(&self, element: &Value) -> bool {
        let mut found = Some(element);
        for key in &self.field {
            found = found.and_then(|v| step(v, key));
        }
        let is = |v: &Value| match v {
            Value::String(text) => text == self.value,
            Value::Null => self.value == "null",
            Value::Bool(flag) => self.value.parse() == Ok(*flag),
            Value::Number(number) => number.to_string() == self.value,
            Value::Array(_) | Value::Object(_) => false,
        };
        let equal = match found {
            Some(Value::Array(items)) => items.iter().any(is),
            Some(value) => is(value),
            None => false,
        };
        equal == self.equal
    }
}

/// `text` cut at each `separator` that is outside `[…]` and outside quotes.
fn split_top(text: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut depth, mut quote, mut start) = (0usize, None, 0usize);
    for (at, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (None, '"' | '\'') if depth > 0 => quote = Some(c),
            (None, '[') => depth += 1,
            (None, ']') => depth = depth.saturating_sub(1),
            (None, _) if c == separator && depth == 0 => {
                parts.push(&text[start..at]);
                start = at + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

fn parse_path(path: &str) -> Result<Vec<Segment<'_>>, String> {
    split_top(path.trim(), '.')
        .into_iter()
        .filter(|s| !s.is_empty())
        .map(parse_segment)
        .collect()
}

fn parse_segment(text: &str) -> Result<Segment<'_>, String> {
    let Some(open) = text.find('[') else {
        return if text.contains(']') {
            Err(format!("`{text}`: a `]` with no `[` before it"))
        } else {
            Ok(Segment {
                key: text,
                filters: Vec::new(),
            })
        };
    };
    let (key, mut rest) = text.split_at(open);
    let mut filters = Vec::new();
    while !rest.is_empty() {
        let unclosed = || format!("`{text}`: a filter is written [field=value]");
        let inner = rest.strip_prefix('[').ok_or_else(unclosed)?;
        let mut quote = None;
        let close = inner.char_indices().find_map(|(at, c)| {
            match (quote, c) {
                (Some(q), _) if c == q => quote = None,
                (None, '"' | '\'') => quote = Some(c),
                (None, ']') => return Some(at),
                _ => {}
            }
            None
        });
        let close = close.ok_or_else(unclosed)?;
        let condition = &inner[..close];
        rest = &inner[close + 1..];
        let (field, value, equal) = match (condition.split_once("!="), condition.split_once('=')) {
            (Some((field, value)), Some((first, _))) if first.len() > field.len() => {
                (field, value, false)
            }
            (_, Some((field, value))) => (field, value, true),
            _ => return Err(unclosed()),
        };
        let value = value.trim();
        let value = ['"', '\'']
            .iter()
            .find_map(|q| value.strip_prefix(*q)?.strip_suffix(*q))
            .unwrap_or(value);
        let field: Vec<&str> = field.trim().split('.').filter(|k| !k.is_empty()).collect();
        if field.is_empty() {
            return Err(unclosed());
        }
        filters.push(Filter {
            field,
            value,
            equal,
        });
    }
    Ok(Segment { key, filters })
}

/// One key into an object, or one index into an array.
fn step<'v>(value: &'v Value, key: &str) -> Option<&'v Value> {
    match value {
        Value::Array(items) => items.get(key.parse::<usize>().ok()?),
        Value::Object(map) => map.get(key),
        _ => None,
    }
}

fn walk(value: &Value, segments: &[Segment<'_>]) -> Value {
    let Some((first, rest)) = segments.split_first() else {
        return value.clone();
    };
    let inner = match first.key {
        "*" | "" => Some(value),
        key => step(value, key),
    };
    let Some(inner) = inner else {
        return Value::Null;
    };
    if first.key != "*" && first.filters.is_empty() {
        return walk(inner, rest);
    }
    let keep = |element: &Value| first.filters.iter().all(|f| f.matches(element));
    match inner {
        Value::Array(items) => Value::Array(
            items
                .iter()
                .filter(|v| keep(v))
                .map(|v| walk(v, rest))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(_, v)| keep(v))
                .map(|(k, v)| (k.clone(), walk(v, rest)))
                .collect(),
        ),
        _ => Value::Null,
    }
}

/// ANSI colors, suppressed when not writing to a terminal or when `NO_COLOR` is set.
pub struct Style {
    enabled: bool,
}

impl Style {
    /// Color only when stdout is a terminal, the user wants it, and the output is not
    /// JSON.
    #[must_use]
    pub fn detect(json_mode: bool) -> Self {
        use std::io::IsTerminal;
        Self {
            enabled: !json_mode
                && std::io::stdout().is_terminal()
                && std::env::var_os("NO_COLOR").is_none(),
        }
    }

    /// No color.
    #[must_use]
    pub fn plain() -> Self {
        Self { enabled: false }
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.enabled {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    /// The text in green.
    #[must_use]
    pub fn green(&self, text: &str) -> String {
        self.paint("32", text)
    }
    /// The text in red.
    #[must_use]
    pub fn red(&self, text: &str) -> String {
        self.paint("31", text)
    }
    /// The text in yellow.
    #[must_use]
    pub fn yellow(&self, text: &str) -> String {
        self.paint("33", text)
    }
    /// The text in blue.
    #[must_use]
    pub fn blue(&self, text: &str) -> String {
        self.paint("34", text)
    }
    /// The text dimmed.
    #[must_use]
    pub fn dim(&self, text: &str) -> String {
        self.paint("2", text)
    }
    /// The text in bold.
    #[must_use]
    pub fn bold(&self, text: &str) -> String {
        self.paint("1", text)
    }
}

/// "1 page", "3 pages" — small thing, but error messages read badly without it.
#[must_use]
pub fn plural(count: usize, singular: &str, plural: &str) -> String {
    if count == 1 {
        format!("{count} {singular}")
    } else {
        format!("{count} {plural}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_is_classified_under_its_contexts() {
        let typed = ConfedError::refused("key_taken", ExitCode::State, "DOCS is taken", None);
        let failure = Failure::of(
            anyhow::Error::from(typed)
                .context("creating the space")
                .context("cloning"),
        );
        assert_eq!(failure.exit, ExitCode::State);
        assert_eq!(failure.entry.kind, Some("key_taken"));
        assert_eq!(
            failure.entry.message,
            "cloning: creating the space: DOCS is taken"
        );
    }

    #[test]
    fn an_api_error_is_classified_without_a_conversion() {
        let refused = ApiError::from_status(403, "no", "GET page 1001");
        let failure = Failure::of(anyhow::Error::from(refused).context("listing pages"));
        assert_eq!(failure.exit, ExitCode::State);
        assert_eq!(failure.entry.kind, Some("no_permission"));
        assert!(failure.entry.hint.is_some());
        assert_eq!(
            failure.entry.message,
            "listing pages: GET page 1001: HTTP 403: no"
        );

        let bare = Failure::of(ApiError::from_status(404, "gone", "GET page 1001").into());
        assert_eq!(bare.exit, ExitCode::NotFound);
        assert_eq!(bare.entry.message, "not found: GET page 1001: gone");
    }

    #[test]
    fn an_unknown_error_names_its_causes() {
        let e = anyhow::Error::from(std::io::Error::other("disk on fire")).context("starting");
        let failure = Failure::of(e);
        assert_eq!(failure.exit, ExitCode::Error);
        assert_eq!(failure.entry.message, "starting: disk on fire");
    }

    #[test]
    fn a_source_is_said_once() {
        let error = ConfedError::io("reading docs/a.md", std::io::Error::other("denied"));
        assert_eq!(
            ErrorEntry::from_error(&error).message,
            "reading docs/a.md: denied"
        );
    }

    #[test]
    fn server_text_cannot_drive_the_terminal() {
        let title = "Plan\u{1b}[2J\u{202e}txt.exe";
        let shown = terminal_safe(title);
        assert!(
            !shown.contains('\u{1b}') && !shown.contains('\u{202e}'),
            "{shown}"
        );
        assert!(
            shown.contains("\\u{1b}[2J") && shown.contains("\\u{202e}"),
            "{shown}"
        );
        let ours = "\u{1b}[1;32mok\u{1b}[0m\n\tnext";
        assert_eq!(terminal_safe(ours), ours);
    }

    #[test]
    fn styles_are_inert_when_disabled() {
        let style = Style::plain();
        assert_eq!(style.green("ok"), "ok");
        assert_eq!(style.red("bad"), "bad");
    }

    #[test]
    fn plurals_read_naturally() {
        assert_eq!(plural(1, "page", "pages"), "1 page");
        assert_eq!(plural(0, "page", "pages"), "0 pages");
        assert_eq!(plural(3, "page", "pages"), "3 pages");
    }

    #[test]
    fn select_picks_parts_of_the_result_or_the_envelope() {
        let envelope = json!({
            "confed": { "exit_code": 0 },
            "result": { "spaces": [
                { "space_key": "DOCS", "result": { "clean": true } },
                { "space_key": "ENG", "result": { "clean": false } },
            ] },
            "warnings": ["careful"],
        });
        assert_eq!(
            select(&envelope, "spaces.*.space_key"),
            json!(["DOCS", "ENG"])
        );
        assert_eq!(select(&envelope, "spaces.1.result.clean"), json!(false));
        assert_eq!(
            select(&envelope, "result.spaces.0.space_key"),
            json!("DOCS")
        );
        assert_eq!(select(&envelope, "confed.exit_code"), json!(0));
        assert_eq!(
            select(&envelope, "spaces.*.space_key,warnings"),
            json!({ "spaces.*.space_key": ["DOCS", "ENG"], "warnings": ["careful"] })
        );
        assert_eq!(select(&envelope, "nothing.here"), Value::Null);
        assert_eq!(select(&envelope, "spaces.9"), Value::Null);
    }

    #[test]
    fn select_keeps_the_keys_of_an_object() {
        let envelope = json!({
            "confed": { "exit_code": 0, "ok": true },
            "result": { "by_space": { "DOCS": { "pages": 4 }, "ENG": { "pages": 2 } } },
        });
        assert_eq!(
            select(&envelope, "by_space.*.pages"),
            json!({ "DOCS": 4, "ENG": 2 })
        );
        assert_eq!(
            select(&envelope, "confed.*"),
            json!({ "exit_code": 0, "ok": true })
        );
        assert_eq!(select(&envelope, "*"), envelope["result"]);
        assert_eq!(
            select(&envelope, "by_space[pages=4]"),
            json!({ "DOCS": { "pages": 4 } })
        );
    }

    #[test]
    fn select_filters_a_list_by_a_field_of_its_elements() {
        let envelope = json!({
            "result": { "permissions": [
                { "subject": { "type": "group", "name": "docs-team" }, "operation": "space:read" },
                { "subject": { "type": "group", "name": "docs-team" }, "operation": "page:create" },
                { "subject": { "type": "user", "name": "Alice Ng" }, "operation": "space:read" },
                { "subject": { "type": "anonymous", "name": null }, "operation": "space:read" },
            ], "subjects": [
                { "subject": "group:a.b", "operations": ["space:read", "page:create"], "count": 2 },
                { "subject": "user:x,y", "operations": ["space:read"], "count": 1 },
            ] },
        });
        assert_eq!(
            select(&envelope, "permissions[subject.name=docs-team].operation"),
            json!(["space:read", "page:create"])
        );
        assert_eq!(
            select(
                &envelope,
                "permissions[subject.type=group][operation!=space:read].operation"
            ),
            json!(["page:create"])
        );
        assert_eq!(
            select(&envelope, "permissions[subject.name=null].subject.type"),
            json!(["anonymous"])
        );
        assert_eq!(
            select(&envelope, "permissions[subject.name=nobody]"),
            json!([])
        );
        assert_eq!(
            select(&envelope, "subjects[subject=group:a.b].count"),
            json!([2])
        );
        assert_eq!(
            select(&envelope, "subjects[subject=user:x,y].count"),
            json!([1])
        );
        assert_eq!(
            select(
                &envelope,
                "permissions[subject.name=\"Alice Ng\"].operation"
            ),
            json!(["space:read"])
        );
        assert_eq!(
            select(&envelope, "subjects[count=2].subject"),
            json!(["group:a.b"])
        );
        assert_eq!(
            select(&envelope, "subjects[operations=page:create].subject"),
            json!(["group:a.b"])
        );
        assert_eq!(
            select(&envelope, "subjects.*[count!=2].subject"),
            json!(["user:x,y"])
        );
        assert_eq!(
            select(
                &envelope,
                "subjects[count=1].subject,permissions.0.operation"
            ),
            json!({ "subjects[count=1].subject": ["user:x,y"], "permissions.0.operation": "space:read" })
        );
    }

    #[test]
    fn a_select_that_cannot_be_read_is_said_before_the_command_runs() {
        for good in [
            "spaces.*.result.clean",
            "a[b=c].d,e",
            "a[b.c!=d][e=f]",
            "*",
            "a[b=]",
        ] {
            assert!(check_select(good).is_ok(), "{good}");
        }
        for bad in ["a[b=c", "a[b]", "a]b", "a[=c]", "a[b=c]d"] {
            assert!(check_select(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn output_carries_warnings_and_exit_codes() {
        let out = Output::new(json!({"a": 1}), "human")
            .with_exit(ExitCode::Differences)
            .warn("careful");
        assert_eq!(out.exit, ExitCode::Differences);
        assert_eq!(out.warnings, ["careful"]);
        assert_eq!(out.result["a"], 1);
    }
}
