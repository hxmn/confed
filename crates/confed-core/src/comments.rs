//! The comment sidecar: `.<slug>/comments.md`.
//!
//! The file is the primary store and `confed comment` is a structured accessor over it,
//! so comments work offline and with plain file tools.
//!
//! Each entry is introduced by an HTML comment carrying its metadata, so the
//! file renders cleanly anywhere while staying machine-parseable. Users add new
//! comments under a `confed:new` marker and resolve with `confed:resolve`.

use crate::error::Result;
use crate::state::CommentRecord;
use confed_api::InlineAnchor;
use std::collections::HashMap;
use std::fmt::Write;
use std::iter::Peekable;
use std::str::Chars;

/// The sidecar's file name, inside a page's sidecar directory.
pub const COMMENTS_FILENAME: &str = "comments.md";

/// What a comment is attached to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidecarKind {
    /// The page as a whole.
    Footer,
    /// A selection of the page's text.
    Inline,
}

impl SidecarKind {
    /// The word the database and `--json` use: `footer` or `inline`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            SidecarKind::Footer => "footer",
            SidecarKind::Inline => "inline",
        }
    }
}

/// One comment of a sidecar, on the server or still a draft.
#[derive(Clone, Debug, PartialEq)]
pub struct SidecarComment {
    /// `None` for a draft that has not been pushed yet.
    pub id: Option<String>,
    /// Whether it is on the page or on a selection of it.
    pub kind: SidecarKind,
    /// The id of the comment this one answers; `None` for the start of a thread.
    pub reply_to: Option<String>,
    /// Who wrote it, as the server names them; `None` for a draft.
    pub author: Option<String>,
    /// When it was written, as an ISO 8601 timestamp; `None` for a draft.
    pub date: Option<String>,
    /// Whether the thread is resolved on the server. Drafts are never resolved.
    pub resolved: bool,
    /// The selection an inline comment is on; `None` for a footer comment.
    pub anchor: Option<InlineAnchor>,
    /// The comment's text as Markdown, without the indentation of its thread.
    pub body: String,
}

impl SidecarComment {
    /// Whether the comment is still to be pushed.
    #[must_use]
    pub fn is_draft(&self) -> bool {
        self.id.is_none()
    }
}

/// What a page's `comments.md` holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sidecar {
    /// The page's id, from the heading; empty when the file has none.
    pub page_id: String,
    /// The page's title, from the heading; empty when the file has none.
    pub title: String,
    /// Every comment in the file, in its order, drafts included.
    pub comments: Vec<SidecarComment>,
    /// Ids the user asked to resolve, via `<!-- confed:resolve id=… -->`.
    pub resolve_requests: Vec<String>,
}

impl Sidecar {
    /// The comments still to be pushed.
    pub fn drafts(&self) -> impl Iterator<Item = &SidecarComment> {
        self.comments.iter().filter(|c| c.is_draft())
    }

    /// The comments not marked resolved, drafts included.
    pub fn unresolved(&self) -> impl Iterator<Item = &SidecarComment> {
        self.comments.iter().filter(|c| !c.resolved)
    }

    /// The inline comments whose text is no longer in the page.
    pub fn orphaned(&self) -> impl Iterator<Item = &SidecarComment> {
        self.comments
            .iter()
            .filter(|c| c.anchor.as_ref().is_some_and(|a| a.orphaned))
    }
}

/// Whether a sidecar already shows the server's comments as `records` has them:
/// the same threads, with the same text and resolved state.
///
/// Use it to tell whether a pull has to rewrite the sidecar. Drafts, resolve requests,
/// anchor context and layout do not count: only the server's comments do.
#[must_use]
pub fn is_current(sidecar: &Sidecar, records: &[CommentRecord]) -> bool {
    let text = |body: &str| body.lines().map(str::trim).collect::<Vec<_>>().join("\n");
    let mut shown: Vec<_> = sidecar
        .comments
        .iter()
        .filter_map(|c| {
            let id = c.id.as_deref()?;
            Some((
                id,
                c.reply_to.as_deref(),
                c.kind,
                c.resolved,
                text(c.body.trim()),
            ))
        })
        .collect();
    let mut stored: Vec<_> = records
        .iter()
        .map(|r| {
            let kind = if r.kind == "inline" {
                SidecarKind::Inline
            } else {
                SidecarKind::Footer
            };
            (
                r.comment_id.as_str(),
                r.parent_comment_id.as_deref(),
                kind,
                r.resolved,
                text(r.body_markdown.trim()),
            )
        })
        .collect();
    shown.sort_by(|a, b| a.0.cmp(b.0));
    stored.sort_by(|a, b| a.0.cmp(b.0));
    shown == stored
}

/// Render the sidecar file for a page.
///
/// `drafts` are the unpushed local entries, put after the server's threads so a refresh
/// does not lose them.
#[must_use]
pub fn render(
    page_id: &str,
    title: &str,
    comments: &[CommentRecord],
    drafts: &[SidecarComment],
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Comments — {title} (page {page_id})");

    if comments.is_empty() && drafts.is_empty() {
        out.push_str("\nNo comments yet. Add one under a `confed:new` marker, or run\n");
        out.push_str("`confed comment add <page> -m \"…\"`.\n");
        return out;
    }

    let roots: Vec<&CommentRecord> = comments
        .iter()
        .filter(|c| c.parent_comment_id.is_none())
        .collect();
    for root in roots {
        out.push('\n');
        write_record(&mut out, root, 0);
        write_replies(&mut out, comments, &root.comment_id, 1);
    }

    for record in comments {
        let orphaned_reply = record
            .parent_comment_id
            .as_ref()
            .is_some_and(|p| !comments.iter().any(|c| &c.comment_id == p));
        if orphaned_reply {
            out.push('\n');
            write_record(&mut out, record, 0);
            write_replies(&mut out, comments, &record.comment_id, 1);
        }
    }

    for draft in drafts {
        out.push('\n');
        write_draft(&mut out, draft);
    }
    out
}

/// [`render`], followed by the resolve requests still waiting to be pushed. Every
/// rewrite of a sidecar goes through here, so queued work is not dropped.
#[must_use]
pub fn render_with_requests(
    page_id: &str,
    title: &str,
    comments: &[CommentRecord],
    drafts: &[SidecarComment],
    resolve_requests: &[String],
) -> String {
    let mut out = render(page_id, title, comments, drafts);
    for id in resolve_requests {
        let _ = writeln!(out, "\n<!-- confed:resolve id={id} -->");
    }
    out
}

fn write_replies(out: &mut String, all: &[CommentRecord], parent: &str, depth: usize) {
    for reply in all
        .iter()
        .filter(|c| c.parent_comment_id.as_deref() == Some(parent))
    {
        out.push('\n');
        write_record(out, reply, depth);
        write_replies(out, all, &reply.comment_id, depth + 1);
    }
}

fn write_record(out: &mut String, record: &CommentRecord, depth: usize) {
    let indent = "  ".repeat(depth);
    let tag = if record.kind == "inline" {
        "confed:inline"
    } else {
        "confed:comment"
    };

    let mut attrs = vec![format!("id={}", record.comment_id)];
    if let Some(parent) = &record.parent_comment_id {
        attrs.push(format!("reply-to={parent}"));
    }
    if let Some(author) = &record.author {
        attrs.push(format!("author={}", quote(author)));
    }
    if let Some(date) = &record.created_at {
        attrs.push(format!("date={date}"));
    }
    if record.resolved {
        attrs.push("resolved=true".to_string());
    }
    if let Some(anchor) = record.anchor.as_ref().and_then(|a| parse_anchor(a)) {
        attrs.push(format!("anchor={}", quote(&anchor.text)));
        if !anchor.context_before.is_empty() {
            attrs.push(format!("context-before={}", quote(&anchor.context_before)));
        }
        if !anchor.context_after.is_empty() {
            attrs.push(format!("context-after={}", quote(&anchor.context_after)));
        }
        if anchor.orphaned {
            attrs.push("orphaned=true".to_string());
        }
    }

    let _ = writeln!(out, "{indent}<!-- {tag} {} -->", attrs.join(" "));
    for line in record.body_markdown.trim().lines() {
        out.push_str(indent.as_str());
        out.push_str(line);
        out.push('\n');
    }
}

fn write_draft(out: &mut String, draft: &SidecarComment) {
    let mut attrs = Vec::new();
    if let Some(parent) = &draft.reply_to {
        attrs.push(format!("reply-to={parent}"));
    }
    if let Some(anchor) = &draft.anchor {
        attrs.push(format!("anchor={}", quote(&anchor.text)));
        if let Some(index) = anchor.match_index {
            attrs.push(format!("occurrence={}", index + 1));
        }
    }
    let suffix = if attrs.is_empty() {
        String::new()
    } else {
        format!(" {}", attrs.join(" "))
    };
    let _ = writeln!(out, "<!-- confed:new{suffix} -->");
    out.push_str(draft.body.trim());
    out.push('\n');
}

fn parse_anchor(json: &str) -> Option<InlineAnchor> {
    serde_json::from_str(json).ok()
}

fn quote(value: &str) -> String {
    // a marker is one line, so breaks inside a value are escaped (ADR-0021#d50)
    let escaped = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r");
    format!("\"{escaped}\"")
}

/// Read a sidecar file back into comments. Text outside confed's markers is ignored.
///
/// # Errors
///
/// Never fails today: a file with no markers reads as an empty sidecar.
pub fn parse(text: &str) -> Result<Sidecar> {
    let mut sidecar = Sidecar::default();

    if let Some(header) = text.lines().find(|l| l.starts_with("# Comments")) {
        if let Some((title, rest)) = header
            .trim_start_matches("# Comments — ")
            .rsplit_once(" (page ")
        {
            sidecar.title = title.to_string();
            sidecar.page_id = rest.trim_end_matches(')').to_string();
        }
    }

    let mut current: Option<SidecarComment> = None;
    let mut body = String::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(marker) = parse_marker(trimmed) {
            if let Some(mut comment) = current.take() {
                comment.body = body.trim().to_string();
                sidecar.comments.push(comment);
            }
            body.clear();

            match marker {
                Marker::Resolve(id) => sidecar.resolve_requests.push(id),
                Marker::Comment(comment) => current = Some(*comment),
            }
            continue;
        }
        if current.is_some() {
            body.push_str(line.trim_start());
            body.push('\n');
        }
    }
    if let Some(mut comment) = current.take() {
        comment.body = body.trim().to_string();
        sidecar.comments.push(comment);
    }

    sidecar
        .comments
        .retain(|c| !(c.is_draft() && c.body.is_empty()));
    Ok(sidecar)
}

enum Marker {
    Comment(Box<SidecarComment>),
    Resolve(String),
}

fn parse_marker(line: &str) -> Option<Marker> {
    let inner = line.strip_prefix("<!--")?.strip_suffix("-->")?.trim();
    let (tag, rest) = inner.split_once(char::is_whitespace).unwrap_or((inner, ""));
    let attrs = parse_attrs(rest);

    match tag {
        "confed:resolve" => attrs.get("id").map(|id| Marker::Resolve(id.clone())),
        "confed:comment" | "confed:inline" | "confed:new" => {
            let kind = if tag == "confed:inline" {
                SidecarKind::Inline
            } else {
                SidecarKind::Footer
            };
            let anchor = attrs.get("anchor").map(|text| InlineAnchor {
                text: text.clone(),
                context_before: attrs.get("context-before").cloned().unwrap_or_default(),
                context_after: attrs.get("context-after").cloned().unwrap_or_default(),
                marker_ref: attrs.get("marker-ref").cloned(),
                orphaned: attrs.get("orphaned").is_some_and(|v| v == "true"),
                match_index: attrs
                    .get("occurrence")
                    .and_then(|n| n.parse::<usize>().ok())
                    .and_then(|n| n.checked_sub(1)),
                ..Default::default()
            });
            Some(Marker::Comment(Box::new(SidecarComment {
                id: attrs.get("id").cloned(),
                kind: if anchor.is_some() && tag == "confed:new" {
                    SidecarKind::Inline
                } else {
                    kind
                },
                reply_to: attrs.get("reply-to").cloned(),
                author: attrs.get("author").cloned(),
                date: attrs.get("date").cloned(),
                resolved: attrs.get("resolved").is_some_and(|v| v == "true"),
                anchor,
                body: String::new(),
            })))
        }
        _ => None,
    }
}

fn parse_attrs(input: &str) -> HashMap<String, String> {
    let mut attrs = HashMap::new();
    let mut rest = input.chars().peekable();
    loop {
        take_while(&mut rest, char::is_whitespace);
        let key = take_while(&mut rest, |c| c != '=' && !c.is_whitespace());
        if key.is_empty() {
            return attrs;
        }
        let value = if rest.next_if_eq(&'=').is_none() {
            String::new()
        } else if rest.next_if_eq(&'"').is_some() {
            take_quoted(&mut rest)
        } else {
            take_while(&mut rest, |c| !c.is_whitespace())
        };
        attrs.insert(key, value);
    }
}

fn take_while(rest: &mut Peekable<Chars<'_>>, accept: impl Fn(char) -> bool) -> String {
    std::iter::from_fn(|| rest.next_if(|&c| accept(c))).collect()
}

fn take_quoted(rest: &mut Peekable<Chars<'_>>) -> String {
    let mut value = String::new();
    while let Some(c) = rest.next().filter(|&c| c != '"') {
        value.push(match c {
            '\\' => match rest.next() {
                Some('n') => '\n',
                Some('r') => '\r',
                Some(escaped) => escaped,
                None => '\\',
            },
            plain => plain,
        });
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str, parent: Option<&str>, body: &str, kind: &str) -> CommentRecord {
        CommentRecord {
            comment_id: id.into(),
            page_id: "163842".into(),
            parent_comment_id: parent.map(str::to_string),
            kind: kind.into(),
            author: Some("Alice Ng".into()),
            created_at: Some("2026-07-30T10:02:00Z".into()),
            body_storage: None,
            body_markdown: body.into(),
            resolved: false,
            anchor: None,
            synced_at: None,
        }
    }

    #[test]
    fn threads_render_with_replies_indented_under_their_parent() {
        let comments = vec![
            record(
                "98211",
                None,
                "Should this mention the VPN setup?",
                "footer",
            ),
            record("98230", Some("98211"), "Yes — adding it.", "footer"),
        ];
        let text = render("163842", "Onboarding", &comments, &[]);

        assert!(text.starts_with("# Comments — Onboarding (page 163842)"));
        assert!(text.contains("<!-- confed:comment id=98211"));
        assert!(text.contains("  <!-- confed:comment id=98230 reply-to=98211"));
        assert!(text.contains("  Yes — adding it."));
    }

    #[test]
    fn rendering_then_parsing_recovers_the_comments() {
        let comments = vec![
            record("98211", None, "Question?", "footer"),
            record("98230", Some("98211"), "Answer.", "footer"),
        ];
        let parsed = parse(&render("163842", "Onboarding", &comments, &[])).unwrap();

        assert_eq!(parsed.page_id, "163842");
        assert_eq!(parsed.title, "Onboarding");
        assert_eq!(parsed.comments.len(), 2);
        assert_eq!(parsed.comments[0].id.as_deref(), Some("98211"));
        assert_eq!(parsed.comments[0].body, "Question?");
        assert_eq!(parsed.comments[1].reply_to.as_deref(), Some("98211"));
        assert_eq!(parsed.comments[1].body, "Answer.");
    }

    #[test]
    fn inline_anchors_survive_the_round_trip() {
        let mut inline = record("77120", None, "Link the checklist template?", "inline");
        inline.anchor = Some(
            serde_json::to_string(&InlineAnchor {
                text: "first week checklist".into(),
                context_before: "during your ".into(),
                context_after: " and then".into(),
                marker_ref: Some("m1".into()),
                orphaned: false,
                ..Default::default()
            })
            .unwrap(),
        );

        let text = render("163842", "Onboarding", &[inline], &[]);
        assert!(text.contains("<!-- confed:inline id=77120"));
        assert!(text.contains(r#"anchor="first week checklist""#));

        let parsed = parse(&text).unwrap();
        let anchor = parsed.comments[0].anchor.as_ref().unwrap();
        assert_eq!(anchor.text, "first week checklist");
        assert_eq!(anchor.context_before, "during your ");
        assert_eq!(parsed.comments[0].kind, SidecarKind::Inline);
    }

    #[test]
    fn an_anchor_at_the_end_of_its_paragraph_keeps_its_marker_on_one_line() {
        let mut inline = record("77120", None, "Still true?", "inline");
        inline.anchor = Some(
            serde_json::to_string(&InlineAnchor {
                text: "ask questions".into(),
                context_before: "and then ".into(),
                context_after: ".\n\nNext paragraph, with a \\n in it".into(),
                ..Default::default()
            })
            .unwrap(),
        );
        let text = render("163842", "Onboarding", std::slice::from_ref(&inline), &[]);
        assert_eq!(
            text.lines().filter(|l| l.contains("confed:inline")).count(),
            1
        );
        assert!(
            text.contains(r#"context-after=".\n\nNext paragraph, with a \\n in it""#),
            "{text}"
        );

        let parsed = parse(&text).unwrap();
        assert_eq!(
            parsed.comments.len(),
            1,
            "a broken marker would hide the comment"
        );
        let anchor = parsed.comments[0].anchor.as_ref().unwrap();
        assert_eq!(
            anchor.context_after,
            ".\n\nNext paragraph, with a \\n in it"
        );
        assert!(is_current(&parsed, &[inline]));
    }

    #[test]
    fn orphaned_anchors_are_flagged_not_dropped() {
        let mut inline = record("77120", None, "Still relevant?", "inline");
        inline.anchor = Some(
            serde_json::to_string(&InlineAnchor {
                text: "deleted text".into(),
                orphaned: true,
                ..Default::default()
            })
            .unwrap(),
        );
        let parsed = parse(&render("1", "P", &[inline], &[])).unwrap();
        assert_eq!(parsed.orphaned().count(), 1);
    }

    #[test]
    fn drafts_are_recognized_and_have_no_id() {
        let text = "# Comments — Onboarding (page 163842)\n\n\
                    <!-- confed:new -->\nReviewed for Q3.\n";
        let parsed = parse(text).unwrap();
        assert_eq!(parsed.comments.len(), 1);
        assert!(parsed.comments[0].is_draft());
        assert_eq!(parsed.comments[0].body, "Reviewed for Q3.");
        assert_eq!(parsed.drafts().count(), 1);
    }

    #[test]
    fn a_draft_reply_records_its_parent() {
        let text = "<!-- confed:new reply-to=98211 -->\nYes, agreed.\n";
        let parsed = parse(text).unwrap();
        assert_eq!(parsed.comments[0].reply_to.as_deref(), Some("98211"));
    }

    #[test]
    fn an_empty_draft_marker_is_ignored() {
        let parsed = parse("<!-- confed:new -->\n\n").unwrap();
        assert!(
            parsed.comments.is_empty(),
            "an empty draft must not be posted"
        );
    }

    #[test]
    fn resolve_requests_are_collected() {
        let text = "<!-- confed:comment id=1 author=\"A\" -->\nbody\n\n\
                    <!-- confed:resolve id=1 -->\n";
        let parsed = parse(text).unwrap();
        assert_eq!(parsed.resolve_requests, ["1"]);
        assert_eq!(parsed.comments.len(), 1);
    }

    #[test]
    fn resolved_state_round_trips_as_an_attribute() {
        let mut resolved = record("1", None, "Done.", "footer");
        resolved.resolved = true;
        let parsed = parse(&render("1", "P", &[resolved], &[])).unwrap();
        assert!(parsed.comments[0].resolved);
        assert_eq!(parsed.unresolved().count(), 0);
    }

    #[test]
    fn drafts_are_preserved_when_the_sidecar_is_refreshed() {
        let draft = SidecarComment {
            id: None,
            kind: SidecarKind::Footer,
            reply_to: None,
            author: None,
            date: None,
            resolved: false,
            anchor: None,
            body: "My unpushed note.".into(),
        };
        let text = render(
            "1",
            "P",
            &[record("9", None, "Server comment", "footer")],
            &[draft],
        );
        let parsed = parse(&text).unwrap();

        assert_eq!(parsed.comments.len(), 2);
        assert_eq!(parsed.drafts().count(), 1);
        assert_eq!(parsed.drafts().next().unwrap().body, "My unpushed note.");
    }

    #[test]
    fn a_sidecar_is_current_while_it_shows_what_the_server_has() {
        let comments = vec![
            record("98211", None, "Question?", "footer"),
            record(
                "98230",
                Some("98211"),
                "Answer:\n\n    indented code\n\nDone.",
                "footer",
            ),
            record("77120", None, "Inline note.", "inline"),
        ];
        let sidecar = parse(&render("163842", "Onboarding", &comments, &[])).unwrap();
        assert!(is_current(&sidecar, &comments));

        let mut edited = comments.clone();
        edited[0].body_markdown = "Another question?".into();
        assert!(!is_current(&sidecar, &edited));

        let mut resolved = comments.clone();
        resolved[2].resolved = true;
        assert!(!is_current(&sidecar, &resolved));

        let mut added = comments.clone();
        added.push(record("98300", None, "New.", "footer"));
        assert!(!is_current(&sidecar, &added));
        assert!(!is_current(&sidecar, &comments[..2]));

        let text = format!(
            "{}\n<!-- confed:new -->\nMine.\n\n<!-- confed:resolve id=77120 -->\n",
            render("163842", "Onboarding", &comments, &[])
        );
        assert!(is_current(&parse(&text).unwrap(), &comments));

        assert!(is_current(&Sidecar::default(), &[]));
        assert!(!is_current(&Sidecar::default(), &comments));
    }

    #[test]
    fn a_reply_whose_parent_is_missing_still_brings_its_own_replies() {
        let comments = vec![
            record("3", Some("2"), "Left without a parent.", "footer"),
            record("4", Some("3"), "A reply to it.", "footer"),
        ];
        let text = render("163842", "Onboarding", &comments, &[]);
        assert!(text.contains("A reply to it."), "{text}");
        assert!(
            is_current(&parse(&text).unwrap(), &comments),
            "every stored comment is shown"
        );
    }

    #[test]
    fn quoted_attribute_values_handle_spaces_and_escapes() {
        let attrs = parse_attrs(r#"id=1 author="Alice \"Al\" Ng" date=2026-01-01 flag=true"#);
        assert_eq!(attrs["id"], "1");
        assert_eq!(attrs["author"], r#"Alice "Al" Ng"#);
        assert_eq!(attrs["date"], "2026-01-01");
        assert_eq!(attrs["flag"], "true");
    }

    #[test]
    fn an_empty_page_gets_guidance_rather_than_a_bare_heading() {
        let text = render("1", "Onboarding", &[], &[]);
        assert!(text.contains("No comments yet"));
        assert!(text.contains("confed:new"));
        assert_eq!(parse(&text).unwrap().comments, [] as [SidecarComment; 0]);
    }

    #[test]
    fn ordinary_markdown_around_markers_is_ignored() {
        let text = "# Comments — P (page 1)\n\nSome prose nobody asked for.\n\n\
                    <!-- confed:comment id=1 -->\nreal body\n";
        let parsed = parse(text).unwrap();
        assert_eq!(parsed.comments.len(), 1);
        assert_eq!(parsed.comments[0].body, "real body");
    }
}
