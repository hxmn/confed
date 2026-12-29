//! Output: a stable JSON envelope for agents, readable text for people.
//!
//! Every command produces the same envelope under `--json`, versioned by
//! `confed.schema`, so scripts can rely on it across releases.

use confed_core::{ConfedError, ExitCode};
use serde::Serialize;
use serde_json::{json, Value};
use std::io::Write;

/// The version of the JSON envelope, `confed.schema` in it: raised only when
/// the envelope or a command's `result` changes incompatibly, not for a new field.
pub const JSON_SCHEMA_VERSION: u32 = 2;

/// What a command that ran to its end produced, for [`emit`] to print.
#[derive(Debug)]
pub struct Output {
    /// The envelope's `result`, shown under `--json`.
    pub result: Value,
    /// The same for people, already formatted; empty prints nothing.
    pub human: String,
    /// The process exit code. Any but `Ok` and `Differences` reports `ok: false`.
    pub exit: ExitCode,
    /// What the user should know though the command succeeded; printed to stderr.
    pub warnings: Vec<String>,
    /// Failures that did not stop the command, one entry each: the pages or
    /// spaces it could not do.
    pub errors: Vec<ErrorEntry>,
}

impl Output {
    /// A successful outcome: exit code 0, with no warnings and no errors.
    pub fn new(result: Value, human: impl Into<String>) -> Self {
        Self {
            result,
            human: human.into(),
            exit: ExitCode::Ok,
            warnings: Vec::new(),
            errors: Vec::new(),
        }
    }

    /// Replace the failures reported beside the result. The exit code stays.
    #[must_use]
    pub fn with_errors(mut self, errors: Vec<ErrorEntry>) -> Self {
        self.errors = errors;
        self
    }

    /// Report what the push behind a `--push` shortcut did not do, as `confed
    /// push` does: exit 8 for a failure, else 4 for a page or file held back.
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

    /// A successful outcome with nothing to show.
    #[must_use]
    pub fn empty() -> Self {
        Self::new(json!({}), String::new())
    }

    /// Leave with `exit` instead of 0.
    #[must_use]
    pub fn with_exit(mut self, exit: ExitCode) -> Self {
        self.exit = exit;
        self
    }

    /// Add one warning.
    #[must_use]
    pub fn warn(mut self, warning: impl Into<String>) -> Self {
        self.warnings.push(warning.into());
        self
    }

    /// Add several warnings, or none.
    #[must_use]
    pub fn warn_all(mut self, warnings: impl IntoIterator<Item = String>) -> Self {
        self.warnings.extend(warnings);
        self
    }

    /// A successful outcome whose `result` is `data`, serialized.
    pub fn from_result<T: Serialize>(data: &T, human: impl Into<String>) -> Self {
        Self::new(
            serde_json::to_value(data).unwrap_or_else(|_| json!({})),
            human,
        )
    }
}

/// One failure, as the JSON envelope lists it under `errors`.
#[derive(Clone, Debug, Serialize)]
pub struct ErrorEntry {
    /// The name of the exit code this failure has on its own: `NOT_FOUND`.
    pub code: &'static str,
    /// What was refused, when confed names it (`key_taken`, `no_permission`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<&'static str>,
    /// What failed, in words.
    pub message: String,
    /// What to do about it, when confed has something to suggest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl ErrorEntry {
    /// The entry for `error`, with its code, kind and hint.
    #[must_use]
    pub fn from_error(error: &ConfedError) -> Self {
        Self {
            code: error.code(),
            kind: error.kind(),
            message: error.full_message(),
            hint: error.hint().map(str::to_string),
        }
    }

    /// The same failure, said of one space: its key goes before the message.
    #[must_use]
    pub fn in_space(mut self, space: &str) -> Self {
        self.message = format!("{space}: {}", self.message);
        self
    }
}

fn print(text: &str) {
    let mut out = std::io::stdout().lock();
    // A closed pipe (`confed … | head`) ends the output, not the process (SPEC-0005#s19)
    let _ = writeln!(out, "{text}").and_then(|()| out.flush());
}

/// Print what a command produced: the envelope under `json_mode`, or only the
/// part of it `select` names (see [`select`]), else the text for people.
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

/// Print the failure that stopped a command: the envelope on stdout under
/// `json_mode`, else the message and hint on stderr.
pub fn emit_error(command: &str, error: &ConfedError, json_mode: bool, duration_ms: u128) {
    emit_error_selected(command, error, json_mode, None, duration_ms);
}

/// [`emit_error`], with `--select` applied to the error envelope as it is to
/// a success: `--select errors.0.message` reads the message of either.
pub fn emit_error_selected(
    command: &str,
    error: &ConfedError,
    json_mode: bool,
    select: Option<&str>,
    duration_ms: u128,
) {
    let entry = ErrorEntry::from_error(error);

    if json_mode {
        let envelope = json!({
            "confed": {
                "schema": JSON_SCHEMA_VERSION,
                "version": env!("CARGO_PKG_VERSION"),
                "command": command,
                "ok": false,
                "exit_code": error.exit_code().as_i32(),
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
    if let Some(hint) = entry.hint {
        let _ = writeln!(stderr, "hint: {}", terminal_safe(&hint));
    }
}

/// `text` fit for a terminal: control characters and bidirectional overrides,
/// which a title from the server can hold, come out escaped (`\u{1b}`). Colours
/// (`ESC [ … m`), newlines and tabs pass. For anything printed for people.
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
    let mut rest = text;
    loop {
        if let Some((colour, tail)) = split_colour(rest) {
            out.push_str(colour);
            rest = tail;
            continue;
        }
        let mut chars = rest.chars();
        let Some(c) = chars.next() else {
            break;
        };
        rest = chars.as_str();
        if unsafe_char(c) {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    std::borrow::Cow::Owned(out)
}

fn split_colour(text: &str) -> Option<(&str, &str)> {
    let parameters = text.strip_prefix("\u{1b}[")?;
    let rest = parameters
        .trim_start_matches(|c: char| c.is_ascii_digit() || c == ';')
        .strip_prefix('m')?;
    text.split_at_checked(text.len() - rest.len())
}

/// The part of an envelope `--select` names.
///
/// A path is dot-separated keys into `result`, or into the envelope when it
/// starts with `confed`, `result`, `errors` or `warnings`. A number indexes an
/// array, `*` takes every element of an array or entry of an object, and
/// `[field=value]` only those that match:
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

/// Check that `--select` can read `path`. Call it before the command runs, so a
/// mistyped path is reported and not answered with `null` after the work.
///
/// # Errors
///
/// The part that cannot be read and why: a `[` that is never closed, a `]` with
/// none before it, or a filter that compares nothing.
pub fn check_select(path: &str) -> Result<(), String> {
    for part in split_top(path, ',') {
        parse_path(part)?;
    }
    Ok(())
}

struct Segment<'a> {
    key: &'a str,
    filters: Vec<Filter<'a>>,
}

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

fn split_top(text: &str, separator: char) -> Vec<&str> {
    let (mut depth, mut quote) = (0usize, None);
    text.split(|c: char| {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (None, '"' | '\'') if depth > 0 => quote = Some(c),
            (None, '[') => depth += 1,
            (None, ']') => depth = depth.saturating_sub(1),
            (None, _) => return c == separator && depth == 0,
            (Some(_), _) => {}
        }
        false
    })
    .collect()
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
        if text.contains(']') {
            return Err(format!("`{text}`: a `]` with no `[` before it"));
        }
        return Ok(Segment {
            key: text,
            filters: Vec::new(),
        });
    };
    let (key, mut rest) = text.split_at(open);
    let mut filters = Vec::new();
    while !rest.is_empty() {
        let unclosed = || format!("`{text}`: a filter is written [field=value]");
        let inner = rest.strip_prefix('[').ok_or_else(unclosed)?;
        let mut quote = None;
        let closes_filter = |c: char| {
            match (quote, c) {
                (Some(q), _) if c == q => quote = None,
                (None, '"' | '\'') => quote = Some(c),
                (None, ']') => return true,
                _ => {}
            }
            false
        };
        let (condition, tail) = inner.split_once(closes_filter).ok_or_else(unclosed)?;
        rest = tail;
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

/// ANSI colors for the text people read. A plain style returns the text as it is,
/// so callers paint without asking whether colors are wanted.
pub struct Style {
    enabled: bool,
}

impl Style {
    /// Colors when stdout is a terminal, `NO_COLOR` is unset and the output is
    /// not JSON; plain otherwise.
    #[must_use]
    pub fn detect(json_mode: bool) -> Self {
        use std::io::IsTerminal;
        Self {
            enabled: !json_mode
                && std::io::stdout().is_terminal()
                && std::env::var_os("NO_COLOR").is_none(),
        }
    }

    /// No colors, for text that is not printed as it is.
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

    /// Paint what is done, new or fine.
    #[must_use]
    pub fn green(&self, text: &str) -> String {
        self.paint("32", text)
    }

    /// Paint a failure, a conflict or a deletion.
    #[must_use]
    pub fn red(&self, text: &str) -> String {
        self.paint("31", text)
    }

    /// Paint what needs attention.
    #[must_use]
    pub fn yellow(&self, text: &str) -> String {
        self.paint("33", text)
    }

    /// Paint what comes from the server.
    #[must_use]
    pub fn blue(&self, text: &str) -> String {
        self.paint("34", text)
    }

    /// Paint secondary text: ids, dates and hints.
    #[must_use]
    pub fn dim(&self, text: &str) -> String {
        self.paint("2", text)
    }

    /// Paint a heading or a name.
    #[must_use]
    pub fn bold(&self, text: &str) -> String {
        self.paint("1", text)
    }
}

/// A count with its noun: `1 page`, `3 pages`.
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
