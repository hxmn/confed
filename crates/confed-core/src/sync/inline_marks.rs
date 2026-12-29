use super::files::write_atomic;
use crate::error::{ConfedError, Result};
use crate::frontmatter::MarkdownFile;
use crate::merge;
use crate::state::CommentRecord;
use crate::workspace::Workspace;
use confed_converter::{marks, InlineMark, Mark, MarkId, MarkIssue, PlacedMark};
use std::collections::HashMap;
use std::path::Path;

/// How inline comment marks are written into page bodies (ADR-0017 §7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarksMode {
    /// `<!--c 77120 Alice Ng: Link the template?-->…<!--/c 77120-->`
    Full,
    /// `<!--c 77120-->…<!--/c 77120-->`
    Ids,
    /// No marks in the body; the sidecar alone.
    Off,
}

impl MarksMode {
    /// The mode a `comments.marks` value names, or `None` for an unknown one.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "full" => Some(MarksMode::Full),
            "ids" => Some(MarksMode::Ids),
            "off" => Some(MarksMode::Off),
            _ => None,
        }
    }

    /// The value `comments.marks` stores for this mode.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            MarksMode::Full => "full",
            MarksMode::Ids => "ids",
            MarksMode::Off => "off",
        }
    }
}

/// Workspace setting that holds the [`MarksMode`].
pub const MARKS_MODE_KEY: &str = "comments.marks";

/// The workspace's mode; [`MarksMode::Full`] when it is unset or unreadable.
pub fn marks_mode(ws: &Workspace) -> MarksMode {
    ws.state()
        .get_meta(MARKS_MODE_KEY)
        .ok()
        .flatten()
        .and_then(|v| MarksMode::parse(&v))
        .unwrap_or(MarksMode::Full)
}

/// A page's open inline comments by Confluence marker ref, for the converter to place as marks.
/// Empty when marks are off.
///
/// # Errors
///
/// The state database cannot be read.
pub fn inline_marks_for(ws: &Workspace, page_id: &str) -> Result<HashMap<String, InlineMark>> {
    let mode = marks_mode(ws);
    if mode == MarksMode::Off {
        return Ok(HashMap::new());
    }
    marks_in_mode(ws, page_id, mode)
}

// Hiding the marks must not make an edit drop a marker (ADR-0021#d100)
pub(super) fn inline_marks_for_upload(
    ws: &Workspace,
    page_id: &str,
) -> Result<HashMap<String, InlineMark>> {
    let mode = match marks_mode(ws) {
        MarksMode::Off => MarksMode::Ids,
        mode => mode,
    };
    marks_in_mode(ws, page_id, mode)
}

fn marks_in_mode(
    ws: &Workspace,
    page_id: &str,
    mode: MarksMode,
) -> Result<HashMap<String, InlineMark>> {
    let records = ws.state().page_comments(page_id)?;
    Ok(live_inline(&records)
        .filter_map(|(record, anchor)| {
            let marker_ref = anchor.marker_ref?;
            Some((
                marker_ref,
                InlineMark {
                    id: record.comment_id.clone(),
                    preview: mark_preview(ws, record, &records, mode),
                },
            ))
        })
        .collect())
}

pub(super) fn marker_gone(stored: Option<&str>, anchor: &confed_api::InlineAnchor) -> bool {
    match (&anchor.marker_ref, stored) {
        (Some(marker), Some(storage)) => !storage.contains(&format!("ac:ref=\"{marker}\"")),
        _ => false,
    }
}

pub(super) fn mark_preview(
    ws: &Workspace,
    record: &CommentRecord,
    all: &[CommentRecord],
    mode: MarksMode,
) -> String {
    if mode != MarksMode::Full {
        return String::new();
    }
    let replies = all
        .iter()
        .filter(|c| c.parent_comment_id.as_deref() == Some(record.comment_id.as_str()))
        .count();
    let author = super::fetch::author_name(ws, record.author.clone());
    marks::preview(author.as_deref(), &record.body_markdown, replies)
}

pub(super) fn live_inline(
    records: &[CommentRecord],
) -> impl Iterator<Item = (&CommentRecord, confed_api::InlineAnchor)> {
    records
        .iter()
        .filter(|c| c.kind == "inline" && !c.resolved && c.parent_comment_id.is_none())
        .filter_map(|c| {
            let anchor: confed_api::InlineAnchor =
                serde_json::from_str(c.anchor.as_deref()?).ok()?;
            Some((c, anchor))
        })
}

/// The stretch of a stripped body a `new` mark means, as `(start, end)`; `None` for an unclosed
/// mark. It can start a character or two before the mark, which may not open a line. Whatever
/// reports or posts a draft uses this.
#[must_use]
pub fn draft_span(body: &str, draft: &Mark) -> Option<(usize, usize)> {
    let end = draft.end?;
    Some((marks::intended_start(body, draft.start), end))
}

/// The anchor a body draft creates: the plain text of `body[start..end]` and which occurrence
/// of it on the page is meant.
#[must_use]
pub fn draft_anchor(body: &str, start: usize, end: usize) -> confed_api::InlineAnchor {
    let selection = marks::plain_text(body.get(start..end).unwrap_or_default())
        .trim()
        .to_string();
    let before = marks::plain_text(body.get(..start).unwrap_or(body));
    let all = marks::plain_text(body);
    let count = all.matches(&selection).count().max(1);
    let index = before.matches(&selection).count().min(count - 1);
    confed_api::InlineAnchor {
        text: selection,
        context_before: crate::reanchor::anchor_at(body, start, end, None).context_before,
        context_after: crate::reanchor::anchor_at(body, start, end, None).context_after,
        marker_ref: None,
        orphaned: false,
        match_index: Some(index),
        match_count: Some(count),
    }
}

/// Checks that every `new` mark in a page file can be posted as written.
///
/// # Errors
///
/// A `new` mark is unclosed, unopened, inside a code block, without comment text, or around no
/// text.
pub fn validate_drafts(file: &MarkdownFile, path: &str) -> Result<()> {
    for issue in &file.mark_issues {
        if !issue.id().is_new() {
            continue;
        }
        let hint = match issue {
            MarkIssue::Unterminated { .. } => "close the span with `<!--/c new-->`",
            MarkIssue::UnmatchedClose { .. } => {
                "open the span with `<!--c new Your comment-->` before the text"
            }
            MarkIssue::InFence { .. } => {
                "Confluence cannot anchor a comment inside a code block; comment on it from the \
                 sidecar with `<!-- confed:new anchor=\"…\" -->` instead"
            }
        };
        return Err(ConfedError::state_with_hint(
            format!("{path}: {issue}"),
            hint,
        ));
    }
    for draft in file.drafts() {
        if draft.draft_body().is_none() {
            return Err(ConfedError::state_with_hint(
                format!(
                    "{path}: line {}: the `new` mark has no comment text",
                    draft.line
                ),
                "write the comment inside the opener: `<!--c new Your comment-->`",
            ));
        }
        if draft.text.trim().is_empty() {
            return Err(ConfedError::state_with_hint(
                format!("{path}: line {}: the `new` mark wraps no text", draft.line),
                "put the opener before the text you are commenting on and the closer after it",
            ));
        }
    }
    Ok(())
}

/// Brings a page file's marks in line with its comments (ADR-0017 §5): refreshes anchors from
/// the marks present, adds marks for open comments whose text is on the page, removes those of
/// resolved or deleted ones, and keeps drafts. Does nothing to a missing, unreadable or
/// conflicted file.
///
/// # Errors
///
/// The state database cannot be read or written, or the file cannot be written.
pub fn sync_marks(ws: &mut Workspace, page_id: &str, page_path: &str) -> Result<()> {
    let mode = marks_mode(ws);

    let abs = ws.absolute(page_path);
    let Ok(content) = std::fs::read_to_string(&abs) else {
        return Ok(());
    };
    let Ok(mut file) = crate::frontmatter::parse(&content, page_path) else {
        return Ok(());
    };
    if merge::has_conflict_markers(&file.body) {
        return Ok(());
    }
    let records = ws.state().page_comments(page_id)?;
    let body = file.body.clone();
    let mut placed: Vec<PlacedMark> = Vec::new();
    let stored = ws.state().get_page(page_id)?.map(|p| p.storage_body);

    for (record, anchor) in live_inline(&records) {
        let id = MarkId::Comment(record.comment_id.clone());
        let note = mark_preview(ws, record, &records, mode);
        let in_file: Vec<&Mark> = file
            .marks
            .iter()
            .filter(|m| m.id == id && m.end.is_some())
            .collect();

        if let Some(first) = in_file.first() {
            if mode != MarksMode::Off {
                for m in &in_file {
                    placed.push(PlacedMark {
                        id: id.clone(),
                        start: m.start,
                        end: m.end.unwrap_or(m.start),
                        note: note.clone(),
                    });
                }
            }
            // A mark can start a character or two late, as it cannot open a line (ADR-0021#d93)
            let end = first.end.unwrap_or(first.start);
            let start = (0..=2)
                .map(|k| first.start.saturating_sub(k))
                .find(|&st| body.get(st..end) == Some(anchor.text.as_str()))
                .unwrap_or(first.start);
            let refreshed =
                crate::reanchor::anchor_at(&body, start, end, anchor.marker_ref.clone());
            if refreshed.text != anchor.text
                || refreshed.context_before != anchor.context_before
                || refreshed.context_after != anchor.context_after
                || anchor.orphaned
            {
                let mut updated = record.clone();
                updated.anchor = serde_json::to_string(&refreshed).ok();
                ws.state().upsert_comment(&updated)?;
            }
            continue;
        }

        if mode == MarksMode::Off {
            continue;
        }
        if marker_gone(stored.as_deref(), &anchor) || anchor.orphaned {
            continue;
        }
        // Only a verbatim hit has an end that can be trusted (ADR-0021#d93)
        let found = crate::reanchor::reanchor(&anchor, &body);
        if let Some(offset) = found
            .offset
            .filter(|_| found.kind != crate::reanchor::MatchKind::Fuzzy)
        {
            let end = offset + anchor.text.len();
            if body.get(offset..end) == Some(anchor.text.as_str()) {
                placed.push(PlacedMark {
                    id,
                    start: offset,
                    end,
                    note,
                });
            }
        }
    }

    for draft in file.drafts() {
        if let Some(end) = draft.end {
            placed.push(PlacedMark {
                id: MarkId::New,
                start: draft.start,
                end,
                note: draft.note.clone(),
            });
        }
    }

    file.marks = placed
        .iter()
        .map(|p| Mark {
            id: p.id.clone(),
            start: p.start,
            end: Some(p.end),
            text: body.get(p.start..p.end).unwrap_or("").to_string(),
            note: p.note.clone(),
            line: 0,
        })
        .collect();
    rewrite_body(&abs, &content, &file.marked_body())
}

pub(super) fn rewrite_body(path: &Path, content: &str, new_body: &str) -> Result<()> {
    let Some((_, body)) = crate::frontmatter::split(content) else {
        return Ok(());
    };
    if body == new_body {
        return Ok(());
    }
    let Some(head) = content.strip_suffix(body) else {
        return Ok(());
    };
    write_atomic(path, &format!("{head}{new_body}"))
}
