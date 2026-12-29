//! The Markdown file format: YAML frontmatter + body.
//!
//! Frontmatter has two halves. The top-level keys `title`, `labels` and
//! `parent_id` are the user's to edit and are synced to the server. Everything
//! under `confed:` is managed by the tool — hand edits are detected and refused
//! rather than silently overwritten. Unknown top-level keys are preserved, so
//! teams can keep their own metadata alongside.

use crate::error::{ConfedError, Result};
use confed_converter::marks::{self, Mark, MarkIssue, PlacedMark};
use serde::{Deserialize, Serialize};
use serde_norway::{Mapping, Value};
use sha2::{Digest, Sha256};

/// Bumped when the frontmatter contract changes in a way tools must notice.
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AttachmentRef {
    pub id: String,
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// The `confed:` block. Written by confed, read-only for everyone else.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Managed {
    pub schema: u32,
    pub page_id: String,
    pub space_key: String,
    /// Base version: the server version this file was last synced with.
    pub version: u32,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<AttachmentRef>,
}

impl Managed {
    pub fn new(page_id: impl Into<String>, space_key: impl Into<String>, version: u32) -> Self {
        Self {
            schema: SCHEMA_VERSION,
            page_id: page_id.into(),
            space_key: space_key.into(),
            version,
            status: "current".into(),
            position: None,
            created: None,
            updated: None,
            author: None,
            attachments: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frontmatter {
    // Writable by the user.
    pub title: String,
    pub labels: Vec<String>,
    pub parent_id: Option<String>,
    /// Absent for a page that does not exist on the server yet.
    pub managed: Option<Managed>,
    /// Any other top-level keys, preserved verbatim in their original order.
    pub extra: Mapping,
}

impl Frontmatter {
    pub fn new_local(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Default::default()
        }
    }

    pub fn page_id(&self) -> Option<&str> {
        self.managed.as_ref().map(|m| m.page_id.as_str())
    }

    pub fn version(&self) -> Option<u32> {
        self.managed.as_ref().map(|m| m.version)
    }

    /// A page confed has never seen on the server.
    pub fn is_new(&self) -> bool {
        self.managed.is_none()
    }
}

/// A parsed `.md` file.
///
/// The body is always the *content*: inline comment marks (design 06) are
/// stripped on the way in and kept in `marks`, so everything that hashes,
/// diffs, merges or uploads a body never sees the layer. [`render`] puts the
/// marks back.
///
/// [`render`]: MarkdownFile::render
#[derive(Clone, Debug, PartialEq)]
pub struct MarkdownFile {
    pub frontmatter: Frontmatter,
    pub body: String,
    /// Inline comment marks that were in the body, with offsets into `body`.
    pub marks: Vec<Mark>,
    /// Malformed marks. Harmless for existing comments; a push refuses a
    /// broken draft.
    pub mark_issues: Vec<MarkIssue>,
}

impl MarkdownFile {
    pub fn new(frontmatter: Frontmatter, body: impl Into<String>) -> Self {
        let stripped = marks::strip(&body.into());
        Self {
            frontmatter,
            body: stripped.body,
            marks: stripped.marks,
            mark_issues: stripped.issues,
        }
    }

    /// Replace the body, keeping the marks that can still be placed in it.
    pub fn set_body(&mut self, body: impl Into<String>) {
        let stripped = marks::strip(&body.into());
        let mut marks = stripped.marks;
        for existing in &self.marks {
            if !marks
                .iter()
                .any(|m| m.id == existing.id && m.text == existing.text)
            {
                marks.push(existing.clone());
            }
        }
        self.body = stripped.body;
        self.marks = marks;
        self.mark_issues = stripped.issues;
    }

    /// Unpushed inline comments written into the body as `new` marks.
    pub fn drafts(&self) -> impl Iterator<Item = &Mark> {
        self.marks.iter().filter(|m| m.id.is_new())
    }

    /// The marks that can still be placed: at their offsets when the text there
    /// is unchanged, otherwise at the unique occurrence of their text. A mark
    /// whose text is gone or ambiguous is left out — the database still knows
    /// the comment, and the next pull re-places it.
    pub fn placed_marks(&self) -> Vec<PlacedMark> {
        let body = &self.body;
        let mut out = Vec::new();
        for m in &self.marks {
            let Some(end) = m.end else { continue };
            let at_offset = end <= body.len()
                && m.start <= end
                && body.is_char_boundary(m.start)
                && body.is_char_boundary(end)
                && body[m.start..end] == m.text;
            let (start, end) = if at_offset {
                (m.start, end)
            } else if !m.text.is_empty() && body.matches(&m.text).count() == 1 {
                let start = body.find(&m.text).unwrap_or(0);
                (start, start + m.text.len())
            } else {
                continue;
            };
            out.push(PlacedMark {
                id: m.id.clone(),
                start,
                end,
                note: m.note.clone(),
            });
        }
        out
    }

    /// The body as it is written to disk: content plus the mark layer.
    pub fn marked_body(&self) -> String {
        if self.marks.is_empty() {
            return self.body.clone();
        }
        marks::apply(&self.body, &self.placed_marks())
    }

    /// Hash of everything the user controls: writable frontmatter plus body.
    ///
    /// Deliberately excludes the `confed:` block so that a version bump written
    /// by push does not make the file look locally modified, and so YAML
    /// formatting noise (quoting, key order, label order) does not either.
    ///
    /// A table's column padding is layout, not content, and is taken out
    /// first: re-padding a table is not an edit.
    pub fn content_hash(&self) -> String {
        self.hash_with(&confed_converter::normalize_table_padding(
            &self.body.replace("\r\n", "\n"),
        ))
    }

    /// Whether this file's body is the one `base` was taken of, whatever its
    /// title, labels or parent now say: what tells a metadata-only change
    /// from an edit of the body.
    pub fn body_matches(&self, base: &crate::state::PageRecord) -> bool {
        let mut as_base = self.clone();
        as_base.frontmatter.title = base.title.clone();
        as_base.frontmatter.labels = base.labels.clone();
        as_base.frontmatter.parent_id = base.parent_id.clone();
        as_base.matches_hash(&base.markdown_hash)
    }

    /// Is this file's content the one `stored` was taken of? Bases recorded
    /// before table padding was normalized hold the hash of the body as it
    /// was, which still counts.
    pub fn matches_hash(&self, stored: &str) -> bool {
        self.content_hash() == stored || self.hash_with(&self.body) == stored
    }

    fn hash_with(&self, body: &str) -> String {
        let fm = &self.frontmatter;
        let mut labels = fm.labels.clone();
        labels.sort();
        labels.dedup();

        let mut hasher = Sha256::new();
        hasher.update(b"title\0");
        hasher.update(fm.title.trim().as_bytes());
        hasher.update(b"\0labels\0");
        hasher.update(labels.join("\u{1}").as_bytes());
        hasher.update(b"\0parent\0");
        hasher.update(fm.parent_id.clone().unwrap_or_default().as_bytes());
        hasher.update(b"\0extra\0");
        hasher.update(
            serde_norway::to_string(&Value::Mapping(fm.extra.clone()))
                .unwrap_or_default()
                .as_bytes(),
        );
        hasher.update(b"\0body\0");
        // Normalize line endings, the trailing newline and blank lines before
        // the body: none is content, and `render` writes neither of the last two.
        hasher.update(
            body.replace("\r\n", "\n")
                .trim_start_matches('\n')
                .trim_end()
                .as_bytes(),
        );
        crate::state::hex(&hasher.finalize())
    }

    /// Serialize to the on-disk form, with a stable key order.
    pub fn render(&self) -> Result<String> {
        let head = self.render_frontmatter()?;
        let marked = self.marked_body();
        let body = marked.trim_start_matches('\n');
        let mut out = String::with_capacity(head.len() + body.len() + 2);
        out.push_str(&head);
        out.push('\n');
        out.push_str(body);
        if !out.ends_with('\n') {
            out.push('\n');
        }
        Ok(out)
    }

    /// The frontmatter block on its own, fences included, as [`Self::render`]
    /// writes it — for replacing a file's frontmatter without touching a byte
    /// of its body.
    pub fn render_frontmatter(&self) -> Result<String> {
        let fm = &self.frontmatter;
        let mut map = Mapping::new();
        map.insert(Value::from("title"), Value::from(fm.title.clone()));
        map.insert(
            Value::from("labels"),
            Value::Sequence(fm.labels.iter().map(|l| Value::from(l.clone())).collect()),
        );
        if let Some(parent) = &fm.parent_id {
            map.insert(Value::from("parent_id"), Value::from(parent.clone()));
        }
        for (k, v) in &fm.extra {
            map.insert(k.clone(), v.clone());
        }
        if let Some(managed) = &fm.managed {
            map.insert(Value::from("confed"), serde_norway::to_value(managed)?);
        }

        let yaml = serde_norway::to_string(&Value::Mapping(map))?;
        let mut out = String::with_capacity(yaml.len() + 8);
        out.push_str("---\n");
        out.push_str(&yaml);
        if !yaml.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("---\n");
        Ok(out)
    }
}

/// Split a file into its raw YAML frontmatter and body.
///
/// Returns `Ok(None)` when the file has no frontmatter at all — such files are
/// not confed pages and are skipped by the scanner rather than treated as errors.
pub fn split(content: &str) -> Option<(&str, &str)> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let rest = content
        .strip_prefix("---\r\n")
        .or_else(|| content.strip_prefix("---\n"))?;

    let mut offset = 0usize;
    for line in rest.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\n', '\r']);
        if trimmed == "---" || trimmed == "..." {
            let yaml = &rest[..offset];
            let body = &rest[offset + line.len()..];
            let body = body
                .strip_prefix("\r\n")
                .or_else(|| body.strip_prefix('\n'));
            return Some((yaml, body.unwrap_or(&rest[offset + line.len()..])));
        }
        offset += line.len();
    }
    None
}

/// Parse a `.md` file. `path` is only used for error messages.
pub fn parse(content: &str, path: &str) -> Result<MarkdownFile> {
    let (yaml, body) = split(content).ok_or_else(|| {
        ConfedError::state_with_hint(
            format!("{path}: no YAML frontmatter found"),
            "confed pages start with a `---` frontmatter block; use `confed new` to scaffold one",
        )
    })?;

    let value: Value = if yaml.trim().is_empty() {
        Value::Mapping(Mapping::new())
    } else {
        serde_norway::from_str(yaml)?
    };
    let Value::Mapping(mut map) = value else {
        return Err(ConfedError::state(format!(
            "{path}: frontmatter must be a YAML mapping"
        )));
    };

    let title = match map.remove(Value::from("title")) {
        Some(Value::String(s)) => s,
        Some(other) => {
            return Err(ConfedError::state(format!(
                "{path}: `title` must be a string, found {other:?}"
            )))
        }
        None => {
            return Err(ConfedError::state_with_hint(
                format!("{path}: frontmatter is missing `title`"),
                "add a `title:` line, or run `confed pull --force` on this page to restore it",
            ))
        }
    };

    let labels = match map.remove(Value::from("labels")) {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Sequence(seq)) => seq
            .into_iter()
            .map(|v| match v {
                // Confluence keeps label names lowercase: `Guide` is the
                // label `guide`, and comparing as written would remove it.
                Value::String(s) => Ok(s.trim().to_lowercase()),
                other => Err(ConfedError::state(format!(
                    "{path}: labels must be strings, found {other:?}"
                ))),
            })
            .collect::<Result<Vec<_>>>()?,
        Some(other) => {
            return Err(ConfedError::state(format!(
                "{path}: `labels` must be a list, found {other:?}"
            )))
        }
    };

    let parent_id = match map.remove(Value::from("parent_id")) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s),
        Some(Value::Number(n)) => Some(n.to_string()),
        Some(other) => {
            return Err(ConfedError::state(format!(
                "{path}: `parent_id` must be a string, found {other:?}"
            )))
        }
    };

    let managed = match map.remove(Value::from("confed")) {
        None | Some(Value::Null) => None,
        Some(value) => Some(serde_norway::from_value::<Managed>(value).map_err(|e| {
            ConfedError::state_with_hint(
                format!("{path}: the `confed:` block is malformed: {e}"),
                "the `confed:` block is tool-managed; `confed pull --force <page>` will rebuild it",
            )
        })?),
    };

    // Line endings are not content: a CRLF file (an editor setting, git's
    // `autocrlf`) reads exactly like its LF copy, so it is neither dirty nor
    // pushed with stray carriage returns.
    let mut file = MarkdownFile::new(
        Frontmatter {
            title,
            labels,
            parent_id,
            managed,
            extra: map,
        },
        body.replace("\r\n", "\n"),
    );
    // A mark's line is reported to a person, who counts from the top of the
    // file, frontmatter included.
    let head = content[..content.len() - body.len()].matches('\n').count();
    for mark in &mut file.marks {
        mark.line += head;
    }
    for issue in &mut file.mark_issues {
        match issue {
            MarkIssue::Unterminated { line, .. }
            | MarkIssue::UnmatchedClose { line, .. }
            | MarkIssue::InFence { line, .. } => *line += head,
        }
    }
    Ok(file)
}

/// Differences between a file's managed block and what confed recorded at the
/// last sync. Any of these means somebody hand-edited tool-managed state.
#[derive(Clone, Debug, PartialEq)]
pub struct Tampering {
    pub field: &'static str,
    pub expected: String,
    pub found: String,
}

/// Detect hand edits to the managed block. `expected` comes from `.state.db`.
pub fn detect_tampering(file: &Managed, expected: &Managed) -> Vec<Tampering> {
    let mut out = Vec::new();
    let mut check = |field: &'static str, expected: String, found: String| {
        if expected != found {
            out.push(Tampering {
                field,
                expected,
                found,
            });
        }
    };
    check("page_id", expected.page_id.clone(), file.page_id.clone());
    check(
        "space_key",
        expected.space_key.clone(),
        file.space_key.clone(),
    );
    check(
        "version",
        expected.version.to_string(),
        file.version.to_string(),
    );
    check(
        "schema",
        expected.schema.to_string(),
        file.schema.to_string(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "---\ntitle: Onboarding\nlabels:\n  - hr\n  - onboarding\nparent_id: '163841'\nteam: platform\nconfed:\n  schema: 1\n  page_id: '163842'\n  space_key: DOCS\n  version: 7\n  status: current\n  attachments:\n    - id: att901\n      file: diagram.png\n      size: 48213\n---\n\n# Onboarding\n\nFirst week checklist.\n";

    #[test]
    fn parses_the_documented_shape() {
        let file = parse(SAMPLE, "Onboarding.md").unwrap();
        let fm = &file.frontmatter;
        assert_eq!(fm.title, "Onboarding");
        assert_eq!(fm.labels, ["hr", "onboarding"]);
        assert_eq!(fm.parent_id.as_deref(), Some("163841"));
        let managed = fm.managed.as_ref().unwrap();
        assert_eq!(managed.page_id, "163842");
        assert_eq!(managed.version, 7);
        assert_eq!(managed.attachments[0].file, "diagram.png");
        assert!(file.body.starts_with("# Onboarding"));
    }

    #[test]
    fn unknown_top_level_keys_survive_a_round_trip() {
        let file = parse(SAMPLE, "x.md").unwrap();
        assert!(file.frontmatter.extra.contains_key(Value::from("team")));
        let rendered = file.render().unwrap();
        assert!(rendered.contains("team: platform"));
        assert_eq!(parse(&rendered, "x.md").unwrap(), file);
    }

    #[test]
    fn render_then_parse_is_stable() {
        let file = parse(SAMPLE, "x.md").unwrap();
        let once = file.render().unwrap();
        let twice = parse(&once, "x.md").unwrap().render().unwrap();
        assert_eq!(once, twice);
    }

    #[test]
    fn a_crlf_copy_hashes_like_the_lf_file() {
        let lf = parse(SAMPLE, "x.md").unwrap();
        let crlf = parse(&SAMPLE.replace('\n', "\r\n"), "x.md").unwrap();
        assert_eq!(crlf.body, lf.body);
        assert_eq!(crlf.content_hash(), lf.content_hash());
    }

    #[test]
    fn content_hash_ignores_managed_fields_and_yaml_noise() {
        let mut file = parse(SAMPLE, "x.md").unwrap();
        let before = file.content_hash();

        // A version bump from push must not look like a local edit.
        file.frontmatter.managed.as_mut().unwrap().version = 99;
        assert_eq!(file.content_hash(), before);

        // Neither does reordering labels or a trailing newline.
        file.frontmatter.labels.reverse();
        file.body.push_str("\n\n");
        assert_eq!(file.content_hash(), before);

        // Real edits do change it.
        file.body.push_str("new sentence\n");
        assert_ne!(file.content_hash(), before);
    }

    /// Blank lines before the body are not content: `render` writes none,
    /// so a body read with one must hash as the file confed writes back.
    #[test]
    fn content_hash_ignores_blank_lines_before_the_body() {
        let file = parse(SAMPLE, "x.md").unwrap();
        let mut padded = file.clone();
        padded.body = format!("\n\r\n{}", file.body);
        assert_eq!(padded.content_hash(), file.content_hash());
        let written = parse(&padded.render().unwrap(), "x.md").unwrap();
        assert_eq!(
            written.content_hash(),
            padded.content_hash(),
            "as written back"
        );

        let mut indented = file.clone();
        indented.body = format!("    {}", file.body);
        assert_ne!(
            indented.content_hash(),
            file.content_hash(),
            "indentation is content"
        );
    }

    #[test]
    fn content_hash_tracks_writable_frontmatter() {
        let base = parse(SAMPLE, "x.md").unwrap();
        let mut renamed = base.clone();
        renamed.frontmatter.title = "Onboarding v2".into();
        assert_ne!(renamed.content_hash(), base.content_hash());

        let mut relabeled = base.clone();
        relabeled.frontmatter.labels.push("new".into());
        assert_ne!(relabeled.content_hash(), base.content_hash());

        let mut moved = base.clone();
        moved.frontmatter.parent_id = Some("999".into());
        assert_ne!(moved.content_hash(), base.content_hash());
    }

    #[test]
    fn files_without_a_managed_block_are_new_pages() {
        let content = "---\ntitle: Draft\n---\n\nbody\n";
        let file = parse(content, "Draft.md").unwrap();
        assert!(file.frontmatter.is_new());
        assert_eq!(file.frontmatter.page_id(), None);
    }

    #[test]
    fn missing_title_explains_how_to_fix_it() {
        let err = parse("---\nlabels: []\n---\nbody\n", "x.md").unwrap_err();
        assert_eq!(err.exit_code(), crate::error::ExitCode::State);
        assert!(err.hint().unwrap().contains("confed"));
    }

    #[test]
    fn missing_frontmatter_is_a_state_error_not_a_panic() {
        let err = parse("# Just markdown\n", "x.md").unwrap_err();
        assert!(err.to_string().contains("no YAML frontmatter"));
    }

    #[test]
    fn crlf_and_bom_are_tolerated() {
        let content = "\u{feff}---\r\ntitle: Windows\r\n---\r\n\r\nbody\r\n";
        let file = parse(content, "x.md").unwrap();
        assert_eq!(file.frontmatter.title, "Windows");
        assert!(file.body.contains("body"));
    }

    #[test]
    fn tampering_with_managed_fields_is_detected() {
        let expected = Managed::new("163842", "DOCS", 7);
        let mut edited = expected.clone();
        edited.page_id = "999".into();
        edited.version = 42;

        let found = detect_tampering(&edited, &expected);
        let fields: Vec<_> = found.iter().map(|t| t.field).collect();
        assert!(fields.contains(&"page_id"));
        assert!(fields.contains(&"version"));
        assert!(detect_tampering(&expected, &expected).is_empty());
    }

    #[test]
    fn body_only_documents_split_correctly() {
        assert_eq!(
            split("---\ntitle: x\n---\nbody\n"),
            Some(("title: x\n", "body\n"))
        );
        assert_eq!(split("no frontmatter"), None);
        // An unterminated block is not frontmatter.
        assert_eq!(split("---\ntitle: x\n"), None);
    }

    #[test]
    fn inline_comment_marks_are_a_layer_over_the_body() {
        let text = "---\ntitle: T\n---\n\nSee <!--c 7 Alice: hm-->this<!--/c 7--> and <!--c new Why?-->that<!--/c new-->.\n";
        let file = parse(text, "T.md").unwrap();
        assert_eq!(file.body, "See this and that.\n");
        assert_eq!(file.marks.len(), 2);
        assert_eq!(file.drafts().count(), 1);

        // Hashing sees content only.
        let plain = parse("---\ntitle: T\n---\n\nSee this and that.\n", "T.md").unwrap();
        assert_eq!(file.content_hash(), plain.content_hash());

        // Rendering puts the layer back exactly.
        assert!(file.render().unwrap().ends_with(
            "See <!--c 7 Alice: hm-->this<!--/c 7--> and <!--c new Why?-->that<!--/c new-->.\n"
        ));
    }

    #[test]
    fn marks_follow_their_text_through_a_body_change() {
        let mut file = parse(
            "---\ntitle: T\n---\n\nA <!--c new q-->draft<!--/c new--> here.\n",
            "T.md",
        )
        .unwrap();
        file.set_body("Intro.\n\nA draft here, moved.\n");
        assert!(file
            .render()
            .unwrap()
            .contains("A <!--c new q-->draft<!--/c new--> here, moved."));

        // Text that is gone or ambiguous drops the mark rather than guessing.
        file.set_body("draft draft\n");
        assert!(!file.render().unwrap().contains("<!--c"));
    }
}
