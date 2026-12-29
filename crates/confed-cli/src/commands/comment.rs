//! `confed comment` — read and write a page's comments.
//!
//! Drafts go into the page file and its `comments.md` sidecar, where a text editor
//! or an agent can make the same edits.

use crate::cli::CommentCommand;
use crate::context::Context;
use crate::output::Output;
use confed_converter::MarkId;
use confed_core::comments::{self, SidecarComment, SidecarKind};
use confed_core::error::{ConfedError, Result};
use confed_core::frontmatter::MarkdownFile;
use confed_core::paths;
use confed_core::sync::{write_atomic, PushOptions, COMMENTS_CHECKED_AT_KEY};
use serde_json::json;
use std::fmt::Write;

/// List, add, answer, resolve, edit or delete comments, as `command` says.
///
/// # Errors
///
/// `ConfedError::NotFound` when no such page, comment or anchor text is here,
/// `ConfedError::Usage` for an empty comment or an ambiguous anchor,
/// `ConfedError::Unsupported` when the server cannot do it, and whatever the
/// server or the files answer.
pub async fn run(ctx: &mut Context, command: &CommentCommand) -> Result<Output> {
    match command {
        CommentCommand::List {
            page,
            unresolved,
            inline,
            refresh,
        } => match ctx.resolve_page(page) {
            Ok(page_id) => {
                let refreshed = if *refresh {
                    Some(refresh_now(ctx, &page_id).await?)
                } else {
                    None
                };
                list(ctx, page, *unresolved, *inline, refreshed)
            }
            Err(_) if ctx.page_id_arg(page).is_ok() => {
                let id = ctx.page_id_arg(page)?;
                list_live(ctx, &id, *unresolved, *inline).await
            }
            Err(e) => Err(e),
        },
        CommentCommand::Add {
            page,
            body,
            anchor,
            occurrence,
            sidecar,
            push,
        } => {
            let placement = AnchorPlacement {
                occurrence: *occurrence,
                sidecar: *sidecar,
            };
            add(
                ctx,
                page,
                body.as_deref(),
                anchor.as_deref(),
                placement,
                None,
                *push,
            )
            .await
        }
        CommentCommand::Reply {
            comment_ids,
            body,
            push,
        } => reply(ctx, comment_ids, body, *push).await,
        CommentCommand::Resolve {
            comment_ids,
            all,
            push,
        } => resolve(ctx, comment_ids, all.as_deref(), *push).await,
        CommentCommand::Edit { comment_id, body } => edit_comment(ctx, comment_id, body).await,
        CommentCommand::Rm { comment_ids } => remove(ctx, comment_ids).await,
        CommentCommand::PruneMarkers {
            page,
            dry_run,
            message,
        } => prune_markers(ctx, page, *dry_run, message.clone()).await,
    }
}

async fn prune_markers(
    ctx: &mut Context,
    page: &str,
    dry_run: bool,
    message: Option<String>,
) -> Result<Output> {
    let page_id = ctx.resolve_page(page)?;
    let client = ctx.build_client()?;
    let engine = ctx.engine(client)?;
    let ws = ctx.workspace_mut()?;
    let _lock = ws.lock()?;
    let pruned = engine.prune_markers(ws, &page_id, dry_run, message).await?;
    let mut human = String::new();
    for (marker, text) in &pruned {
        let verb = if dry_run { "would remove" } else { "removed" };
        let _ = writeln!(human, "  {verb} marker {marker} around \"{text}\"");
    }
    if pruned.is_empty() {
        human.push_str("No orphan markers on this page.\n");
    } else if dry_run {
        human.push_str("Dry run — nothing was changed.\n");
    }
    let markers: Vec<serde_json::Value> = pruned
        .iter()
        .map(|(r, text)| json!({ "ref": r, "text": text }))
        .collect();
    Ok(Output::new(
        json!({ "page_id": page_id, "dry_run": dry_run, "removed": markers }),
        human,
    ))
}

async fn push_now(ctx: &mut Context, pages: Vec<String>) -> Result<confed_core::sync::PushOutcome> {
    let client = ctx.build_client()?;
    let engine = ctx.engine(client)?;
    let ws = ctx.workspace_mut()?;
    let _lock = ws.lock()?;
    engine.push(ws, &comment_push(pages)).await
}

fn comment_push(pages: Vec<String>) -> PushOptions {
    // No page edits, no attachments, no other page's drafts (ADR-0021#d126)
    PushOptions {
        scope: pages,
        with_comments: true,
        comments_only: true,
        ..Default::default()
    }
}

async fn refresh_now(ctx: &mut Context, page_id: &str) -> Result<bool> {
    let client = ctx.build_client()?;
    let engine = ctx.engine(client)?;
    let ws = ctx.workspace_mut()?;
    let _lock = ws.lock()?;
    engine.refresh_comments(ws, page_id).await
}

fn with_failures(mut output: Output, failed: &[confed_core::sync::FailedPage]) -> Output {
    for failure in failed {
        output = output.warn(failure.error.clone());
    }
    if !failed.is_empty() {
        output.exit = confed_core::error::ExitCode::Partial;
    }
    output
}

fn comment_results(outcome: &confed_core::sync::PushOutcome) -> serde_json::Value {
    json!({
        "comments_added": outcome.comments_added,
        "replies_added": outcome.replies_added,
        "comments_resolved": outcome.comments_resolved,
    })
}

async fn reply(ctx: &mut Context, ids: &[String], body: &str, push: bool) -> Result<Output> {
    if body.trim().is_empty() {
        return Err(ConfedError::usage("the comment body is empty"));
    }
    let mut queued = Vec::new();
    for id in ids {
        let page_id = page_of_comment(ctx, id)?;
        let mut sidecar = read_sidecar(&sidecar_path(ctx, &page_id)?, &page_id)?;
        sidecar.comments.push(SidecarComment {
            id: None,
            kind: SidecarKind::Footer,
            reply_to: Some(id.clone()),
            author: None,
            date: None,
            resolved: false,
            anchor: None,
            body: body.to_string(),
        });
        write_sidecar(ctx, &page_id, &sidecar)?;
        queued.push(json!({ "reply_to": id, "page_id": page_id }));
    }
    let mut result = json!({ "queued": queued, "draft": !push });
    let mut failed = Vec::new();
    let human = if push {
        let pages: Vec<String> = queued
            .iter()
            .filter_map(|q| q["page_id"].as_str().map(str::to_string))
            .collect();
        let outcome = push_now(ctx, pages).await?;
        failed.clone_from(&outcome.failed);
        // `result` is the old name of `push`, kept for scripts (ADR-0021#d128)
        result["push"] = comment_results(&outcome);
        result["result"] = comment_results(&outcome);
        result["draft"] = json!(!outcome.failed.is_empty());
        let (posted, mut human) = posted_replies(ctx, &queued, &outcome.replies_added)?;
        result["posted"] = json!(outcome.replies_added);
        result["replies"] = json!(posted);
        let _ = writeln!(
            human,
            "Posted {}.",
            crate::output::plural(outcome.replies_added.len(), "reply", "replies")
        );
        human
    } else {
        format!(
            "Queued {}. {}",
            crate::output::plural(ids.len(), "reply", "replies"),
            ctx.style.dim("Run `confed push` to post.\n")
        )
    };
    Ok(with_failures(Output::new(result, human), &failed))
}

fn posted_replies(
    ctx: &Context,
    queued: &[serde_json::Value],
    posted_ids: &[String],
) -> Result<(Vec<serde_json::Value>, String)> {
    let mut asked: Vec<(String, String)> = queued
        .iter()
        .filter_map(|q| {
            Some((
                q["page_id"].as_str()?.to_string(),
                q["reply_to"].as_str()?.to_string(),
            ))
        })
        .collect();
    let mut posted = Vec::new();
    let mut human = String::new();
    for reply in posted_ids {
        let Some(page_id) = asked.first().map(|(p, _)| p.clone()) else {
            break;
        };
        let records = ctx.workspace()?.state().page_comments(&page_id)?;
        let Some(r) = records.iter().find(|r| &r.comment_id == reply) else {
            continue;
        };
        let parent = r.parent_comment_id.clone().unwrap_or_default();
        let root_of = |id: &str| {
            let mut current = id.to_string();
            while let Some(p) = records
                .iter()
                .find(|c| c.comment_id == current)
                .and_then(|c| c.parent_comment_id.clone())
            {
                current = p;
            }
            current
        };
        let index = asked
            .iter()
            .position(|(_, a)| *a == parent || root_of(a) == parent)
            .unwrap_or(0);
        // An inline thread is one level deep, so the server moves some replies (SPEC-0002#s43)
        let (_, requested) = asked.remove(index);
        let _ = write!(human, "  reply    {} on {parent}", r.comment_id);
        if requested != parent {
            let _ = write!(
                human,
                " (asked for {requested}; an inline thread is one level deep)"
            );
        }
        human.push('\n');
        posted.push(json!({
            "id": r.comment_id,
            "reply_to": requested,
            "parent": parent,
            "kind": r.kind,
        }));
    }
    Ok((posted, human))
}

async fn edit_comment(ctx: &mut Context, id: &str, body: &str) -> Result<Output> {
    if body.trim().is_empty() {
        return Err(ConfedError::usage("the comment body is empty"));
    }
    let client = ctx.build_client()?;
    let engine = ctx.engine(client)?;
    let ws = ctx.workspace_mut()?;
    let _lock = ws.lock()?;
    engine.edit_comment(ws, id, body).await?;
    Ok(Output::new(
        json!({ "comment_id": id, "edited": true }),
        format!("Edited {id}.\n"),
    ))
}

async fn remove(ctx: &mut Context, ids: &[String]) -> Result<Output> {
    for id in ids {
        page_of_comment(ctx, id)?;
    }
    if !ctx.global.yes && ctx.is_interactive() {
        let question = format!(
            "Delete {} and their replies on the server?",
            crate::output::plural(ids.len(), "comment", "comments")
        );
        if !crate::prompt::confirm(&question, false)? {
            return Ok(Output::new(
                json!({ "deleted": [], "cancelled": true }),
                "Cancelled: nothing was deleted.\n".to_string(),
            ));
        }
    }
    let client = ctx.build_client()?;
    let engine = ctx.engine(client)?;
    let ws = ctx.workspace_mut()?;
    let _lock = ws.lock()?;
    let mut deleted = Vec::new();
    let mut replies = Vec::new();
    let mut failed: Vec<crate::output::ErrorEntry> = Vec::new();
    let mut first_exit = None;
    for id in ids {
        // A refusal must not hide the ones already deleted (ADR-0021#d129)
        match engine.delete_comment(ws, id).await {
            Ok(gone) => {
                replies.extend(gone);
                deleted.push(id.clone());
            }
            Err(e) => {
                first_exit.get_or_insert(e.exit_code());
                let mut entry = crate::output::ErrorEntry::from_error(&e);
                entry.message = format!("comment {id}: {}", entry.message);
                failed.push(entry);
            }
        }
    }
    let mut human = format!(
        "Deleted {}",
        crate::output::plural(deleted.len(), "comment", "comments")
    );
    if !replies.is_empty() {
        let _ = write!(
            human,
            " and {}",
            crate::output::plural(replies.len(), "reply", "replies")
        );
    }
    human.push_str(".\n");
    let failures = failed.len();
    let deleted_any = !deleted.is_empty();
    let mut output = Output::new(
        json!({ "deleted": deleted, "replies_deleted": replies }),
        human,
    )
    .with_errors(failed);
    if failures > 0 {
        output.exit = match (deleted_any, first_exit) {
            (false, Some(exit)) => exit,
            _ => confed_core::ExitCode::Partial,
        };
    }
    Ok(output)
}

fn read_sidecar(path: &std::path::Path, page_id: &str) -> Result<comments::Sidecar> {
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    if existing.is_empty() {
        return Ok(comments::Sidecar {
            page_id: page_id.to_string(),
            ..Default::default()
        });
    }
    comments::parse(&existing)
}

fn sidecar_path(ctx: &Context, page_id: &str) -> Result<std::path::PathBuf> {
    let ws = ctx.workspace()?;
    let record = ws
        .state()
        .get_page(page_id)?
        .ok_or_else(|| ConfedError::NotFound(format!("no page {page_id}")))?;
    Ok(ws
        .absolute(&paths::sidecar_for(&record.local_path))
        .join(comments::COMMENTS_FILENAME))
}

#[derive(Clone, Copy, Debug, Default)]
struct AnchorPlacement {
    occurrence: Option<usize>,
    sidecar: bool,
}

fn page_file(ctx: &Context, page_id: &str) -> Result<(std::path::PathBuf, String, MarkdownFile)> {
    let ws = ctx.workspace()?;
    let record = ws
        .state()
        .get_page(page_id)?
        .ok_or_else(|| ConfedError::NotFound(format!("no page {page_id}")))?;
    let path = ws.absolute(&record.local_path);
    let content = std::fs::read_to_string(&path)
        .map_err(|e| ConfedError::io(format!("reading {}", record.local_path), e))?;
    let file = confed_core::frontmatter::parse(&content, &record.local_path)?;
    Ok((path, content, file))
}

async fn list_live(
    ctx: &Context,
    page_id: &str,
    unresolved: bool,
    inline_only: bool,
) -> Result<Output> {
    let client = ctx.build_client()?;
    let comments = match client
        .list_comments(&confed_api::PageId::new(page_id))
        .await
    {
        Ok(c) => c,
        Err(confed_api::ApiError::NotFound(_)) => {
            return Err(ConfedError::NotFound(format!(
                "page {page_id} is not in this workspace and does not exist on the server"
            )))
        }
        Err(e) => return Err(e.into()),
    };
    let root_resolved = |c: &confed_api::Comment| {
        let mut current = c;
        while let Some(parent) = current.parent_comment_id.as_ref() {
            match comments.iter().find(|p| &p.id == parent) {
                Some(p) => current = p,
                None => break,
            }
        }
        current.resolved
    };
    let mut entries = Vec::new();
    let mut human = String::new();
    for c in &comments {
        let resolved = root_resolved(c);
        let inline = c.kind == confed_api::CommentKind::Inline;
        if (unresolved && resolved) || (inline_only && !inline) {
            continue;
        }
        let body = confed_converter::storage_fragment_to_markdown(&c.body_storage)
            .unwrap_or_else(|_| c.body_storage.clone());
        let indent = if c.parent_comment_id.is_some() {
            "    "
        } else {
            ""
        };
        let _ = writeln!(
            human,
            "{indent}{} {} {}",
            ctx.style.bold(c.author.as_deref().unwrap_or("unknown")),
            ctx.style.dim(c.created_at.as_deref().unwrap_or_default()),
            if resolved {
                ctx.style.green("(resolved)")
            } else {
                String::new()
            }
        );
        for line in body.trim().lines() {
            let _ = writeln!(human, "{indent}  {line}");
        }
        human.push('\n');
        let anchor = c.anchor.as_ref().filter(|_| c.parent_comment_id.is_none());
        entries.push(json!({
            "id": c.id.0,
            "kind": if inline { "inline" } else { "footer" },
            "author": c.author,
            "created": c.created_at,
            "resolved": resolved,
            "thread_resolved": resolved,
            "reply_to": c.parent_comment_id.as_ref().map(|p| p.0.clone()),
            "anchor": anchor.map(|a| json!({ "text": a.text, "orphaned": a.orphaned })),
            "body_markdown": body.trim(),
        }));
    }
    if entries.is_empty() {
        human.push_str("No comments.\n");
    }
    Ok(Output::new(
        json!({ "page_id": page_id, "source": "server", "comments": entries }),
        human,
    )
    .warn(format!(
        "page {page_id} is not in this workspace; these comments were read from the server"
    )))
}

#[expect(
    clippy::too_many_lines,
    reason = "one listing: the text and the JSON of a comment are written side by side"
)]
fn list(
    ctx: &Context,
    page: &str,
    unresolved: bool,
    inline_only: bool,
    refreshed: Option<bool>,
) -> Result<Output> {
    let page_id = ctx.resolve_page(page)?;
    let records = ctx.workspace()?.state().page_comments(&page_id)?;
    // An edit made in the browser since is not in the local copy (ADR-0021#d124)
    let checked_at = match refreshed {
        Some(_) => Some(confed_core::state::now()),
        None => ctx.workspace()?.state().get_meta(COMMENTS_CHECKED_AT_KEY)?,
    };
    let marks = page_file(ctx, &page_id)
        .map(|(_, _, f)| f.marks)
        .unwrap_or_default();

    let thread_resolved = |record: &confed_core::state::CommentRecord| {
        let mut current = record;
        for _ in 0..records.len() {
            let Some(parent) = current.parent_comment_id.as_deref() else {
                break;
            };
            match records.iter().find(|r| r.comment_id == parent) {
                Some(p) => current = p,
                None => break,
            }
        }
        current.resolved
    };

    let mut human = String::new();
    let mut entries = Vec::new();
    for record in &records {
        let resolved = thread_resolved(record);
        if unresolved && resolved {
            continue;
        }
        if inline_only && record.kind != "inline" {
            continue;
        }
        // Only a thread's root is anchored (SPEC-0002#s43)
        let anchor: Option<confed_api::InlineAnchor> = record
            .anchor
            .as_deref()
            .filter(|_| record.parent_comment_id.is_none())
            .and_then(|a| serde_json::from_str(a).ok());

        let indent = if record.parent_comment_id.is_some() {
            "    "
        } else {
            ""
        };
        let _ = writeln!(
            human,
            "{indent}{} {} {}",
            ctx.style
                .bold(&record.author.clone().unwrap_or_else(|| "unknown".into())),
            ctx.style
                .dim(&record.created_at.clone().unwrap_or_default()),
            if resolved {
                ctx.style.green("(resolved)")
            } else {
                String::new()
            }
        );
        let mark = marks
            .iter()
            .find(|m| m.id == MarkId::Comment(record.comment_id.clone()) && m.end.is_some());
        if let Some(anchor) = &anchor {
            let _ = writeln!(
                human,
                "{indent}  {} {}{}",
                ctx.style.dim("on:"),
                if anchor.orphaned {
                    ctx.style
                        .yellow(&format!("\"{}\" (anchor text is gone)", anchor.text))
                } else {
                    format!("\"{}\"", anchor.text)
                },
                mark.map(|m| ctx.style.dim(&format!("  L{}", m.line)))
                    .unwrap_or_default()
            );
        }
        for line in record.body_markdown.lines() {
            let _ = writeln!(human, "{indent}  {line}");
        }
        let _ = writeln!(human);

        entries.push(json!({
            "id": record.comment_id,
            "kind": record.kind,
            "author": record.author,
            "created": record.created_at,
            "resolved": resolved,
            "thread_resolved": resolved,
            "reply_to": record.parent_comment_id,
            "anchor": anchor.map(|a| json!({
                "text": a.text,
                "orphaned": a.orphaned,
                "placed": mark.is_some(),
                "line": mark.map(|m| m.line),
            })),
            "body_markdown": record.body_markdown,
        }));
    }
    if entries.is_empty() {
        human.push_str("No comments.\n");
    }

    let orphans = confed_core::sync::orphan_markers(ctx.workspace()?, &page_id)?;
    if !orphans.is_empty() {
        let _ = writeln!(
            human,
            "{}",
            ctx.style.yellow(&format!(
                "{} in the page belong to no comment (left by deleted comments?):",
                crate::output::plural(orphans.len(), "inline marker", "inline markers")
            ))
        );
        for (r, text) in &orphans {
            let _ = writeln!(human, "  {} on \"{text}\"", ctx.style.dim(r));
        }
    }
    let orphan_markers: Vec<serde_json::Value> = orphans
        .iter()
        .map(|(r, text)| json!({ "ref": r, "text": text }))
        .collect();

    let as_of = match (refreshed, &checked_at) {
        (Some(true), _) => "Read from the server just now; comments.md was updated.".to_string(),
        (Some(false), _) => "Read from the server just now; nothing had changed.".to_string(),
        (None, Some(when)) => {
            format!("As of {when}; `--refresh` reads them from the server again.")
        }
        (None, None) => "Not checked against the server by this confed yet; `--refresh` reads \
                         them from it."
            .to_string(),
    };
    let _ = writeln!(human, "{}", ctx.style.dim(&as_of));

    let mut result = json!({
        "page_id": page_id,
        "source": "local",
        "comments": entries,
        "orphan_markers": orphan_markers,
        "checked_at": checked_at,
        "refreshed": refreshed.is_some(),
    });
    if let Some(changed) = refreshed {
        result["changed"] = json!(changed);
    }
    let output = Output::new(result, human);
    let gone = ctx
        .workspace()?
        .state()
        .get_remote(&page_id)?
        .is_some_and(|r| r.deleted);
    Ok(if gone {
        output.warn(format!(
            "page {page_id} was deleted on the server (as of the last fetch); these are the \
             comments confed last saw, not live ones — `confed pull` removes the page locally"
        ))
    } else {
        output
    })
}

async fn add(
    ctx: &mut Context,
    page: &str,
    body: Option<&str>,
    anchor: Option<&str>,
    placement: AnchorPlacement,
    reply_to: Option<String>,
    push: bool,
) -> Result<Output> {
    let page_id = ctx.resolve_page(page)?;

    let body = comment_body(ctx, body)?;

    let mut sidecar_reason: Option<&str> = None;
    let mut selection = None;
    if let Some(anchor_text) = anchor {
        selection = Some(check_anchor(
            ctx,
            &page_id,
            anchor_text,
            placement.occurrence,
        )?);
        let (flavor, caps) = ctx.capabilities()?;
        if !caps.inline_comment_create {
            return Err(ConfedError::Unsupported(format!(
                "creating inline comments is not available on Confluence {flavor}"
            )));
        }
        let body_draft = if placement.sidecar {
            None
        } else {
            body_draft(ctx, &page_id, anchor_text, placement.occurrence, &body)?
        };
        if body_draft.is_none() && !placement.sidecar {
            sidecar_reason = Some(
                "the text cannot carry a mark in the page body (it is inside a ```confluence \
                 block, reads differently in the Markdown, or the comment is more than one line)",
            );
        }
        if let Some((path, line)) = body_draft {
            let mut human = format!(
                "Added a draft inline comment at line {line} of {}\n",
                path.display()
            );
            let result = json!({
                "page_id": page_id, "draft": true, "body": body, "anchor": anchor_text,
                "line": line, "written_to": "body",
            });
            if push {
                return post_drafts(ctx, page_id, result).await;
            }
            human.push_str(&ctx.style.dim("Run `confed push` to post it.\n"));
            return Ok(Output::new(result, human));
        }
    }

    let path = sidecar_path(ctx, &page_id)?;
    let mut sidecar = read_sidecar(&path, &page_id)?;

    sidecar.comments.push(SidecarComment {
        id: None,
        kind: if anchor.is_some() {
            SidecarKind::Inline
        } else {
            SidecarKind::Footer
        },
        reply_to,
        author: None,
        date: None,
        resolved: false,
        anchor: anchor.map(|text| confed_api::InlineAnchor {
            text: text.to_string(),
            match_index: placement.occurrence.map(|n| n - 1),
            match_count: selection.as_ref().and_then(|s| s.match_count),
            ..Default::default()
        }),
        body: body.clone(),
    });

    write_sidecar(ctx, &page_id, &sidecar)?;

    let mut human = format!("Added a draft comment to {}\n", path.display());
    if let Some(reason) = sidecar_reason {
        let _ = writeln!(human, "  in comments.md, not the page body: {reason}");
    }
    let result = json!({
        "page_id": page_id,
        "draft": true,
        "body": body,
        "anchor": anchor,
        "written_to": "sidecar",
        "sidecar_reason": sidecar_reason,
    });

    if push {
        return post_drafts(ctx, page_id, result).await;
    }
    human.push_str(&ctx.style.dim("Run `confed push` to post it.\n"));

    Ok(Output::new(result, human))
}

fn comment_body(ctx: &Context, given: Option<&str>) -> Result<String> {
    let body = match given {
        Some(text) => text.to_string(),
        None if ctx.is_interactive() => crate::prompt::read_line("Comment: ")?,
        None => {
            return Err(ConfedError::usage_with_hint(
                "no comment body",
                "pass -m \"your comment\"",
            ))
        }
    };
    if body.trim().is_empty() {
        return Err(ConfedError::usage("the comment body is empty"));
    }
    Ok(body)
}

async fn post_drafts(
    ctx: &mut Context,
    page_id: String,
    mut result: serde_json::Value,
) -> Result<Output> {
    let outcome = push_now(ctx, vec![page_id.clone()]).await?;
    result["posted"] = json!(outcome.comments_added);
    result["comments"] = posted_details(ctx, &page_id, &outcome.comments_added)?;
    result["draft"] = json!(!outcome.failed.is_empty());
    let human = format!("Posted {} comment(s).\n", outcome.comments_added.len());
    Ok(with_failures(Output::new(result, human), &outcome.failed))
}

async fn resolve(
    ctx: &mut Context,
    ids: &[String],
    all: Option<&str>,
    push: bool,
) -> Result<Output> {
    let (flavor, caps) = ctx.capabilities()?;
    if !caps.comment_resolve {
        return Err(ConfedError::Unsupported(format!(
            "resolving comments is not available on Confluence {flavor}"
        )));
    }
    let data_center = flavor == confed_api::Flavor::DataCenter;

    let mut page_and_thread: Vec<(String, String)> = Vec::new();
    let mut skipped: Vec<serde_json::Value> = Vec::new();
    match all {
        Some(page) => {
            let page_id = ctx.resolve_page(page)?;
            for c in ctx.workspace()?.state().page_comments(&page_id)? {
                if c.parent_comment_id.is_some() || c.resolved {
                    continue;
                }
                if data_center && c.kind != "inline" {
                    skipped.push(json!({ "id": c.comment_id, "reason": "page comments cannot be resolved on Data Center" }));
                    continue;
                }
                page_and_thread.push((page_id.clone(), c.comment_id));
            }
        }
        None => {
            for id in ids {
                page_and_thread.push((page_of_comment(ctx, id)?, id.clone()));
            }
        }
    }

    for (page_id, id) in &page_and_thread {
        let path = sidecar_path(ctx, page_id)?;
        let mut content = std::fs::read_to_string(&path).unwrap_or_default();
        if content.contains(&format!("confed:resolve id={id} ")) {
            continue;
        }
        if !content.is_empty() && !content.ends_with('\n') {
            content.push('\n');
        }
        let _ = writeln!(content, "\n<!-- confed:resolve id={id} -->");
        write_atomic(&path, &content)?;
    }

    let ids: Vec<&String> = page_and_thread.iter().map(|(_, id)| id).collect();
    let waits_in_sidecar = !push && !page_and_thread.is_empty();
    let mut result = json!({ "queued": ids, "skipped": skipped, "draft": waits_in_sidecar });
    let mut human = String::new();
    for s in &skipped {
        let _ = writeln!(
            human,
            "  skipped  {} — {}",
            s["id"].as_str().unwrap_or(""),
            s["reason"].as_str().unwrap_or("")
        );
    }
    let mut failed = Vec::new();
    if push && !page_and_thread.is_empty() {
        let pages: Vec<String> = page_and_thread
            .iter()
            .map(|(page, _)| page.clone())
            .collect();
        let outcome = push_now(ctx, pages).await?;
        failed.clone_from(&outcome.failed);
        // `result` is the old name of `push`, kept for scripts (ADR-0021#d128)
        result["push"] = comment_results(&outcome);
        result["result"] = comment_results(&outcome);
        result["draft"] = json!(!outcome.failed.is_empty());
        for id in &outcome.comments_resolved {
            let _ = writeln!(human, "  resolved {id}");
        }
        let _ = writeln!(
            human,
            "Resolved {}.",
            crate::output::plural(outcome.comments_resolved.len(), "thread", "threads")
        );
    } else if page_and_thread.is_empty() {
        human.push_str("No open threads to resolve.\n");
    } else {
        let _ = writeln!(
            human,
            "Queued {} in the sidecar. {}",
            crate::output::plural(page_and_thread.len(), "resolve", "resolves"),
            ctx.style.dim("Run `confed push` to apply.")
        );
    }
    Ok(with_failures(Output::new(result, human), &failed))
}

fn write_sidecar(ctx: &Context, page_id: &str, sidecar: &comments::Sidecar) -> Result<()> {
    let ws = ctx.workspace()?;
    let record = ws
        .state()
        .get_page(page_id)?
        .ok_or_else(|| ConfedError::NotFound(format!("no page {page_id}")))?;
    let records = ws.state().page_comments(page_id)?;
    let drafts: Vec<SidecarComment> = sidecar
        .comments
        .iter()
        .filter(|c| c.is_draft())
        .cloned()
        .collect();

    let path = sidecar_path(ctx, page_id)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| ConfedError::io(format!("creating {}", parent.display()), e))?;
    }
    let text = comments::render_with_requests(
        page_id,
        &record.title,
        &records,
        &drafts,
        &sidecar.resolve_requests,
    );
    write_atomic(&path, &text)
}

fn body_draft(
    ctx: &Context,
    page_id: &str,
    anchor: &str,
    occurrence: Option<usize>,
    body: &str,
) -> Result<Option<(std::path::PathBuf, usize)>> {
    if body.contains('\n') || body.contains("--") {
        return Ok(None);
    }
    let (path, original, mut file) = page_file(ctx, page_id)?;
    let Ok((start, end)) = locate_anchor(&file, anchor, occurrence) else {
        return Ok(None);
    };
    let before = file.drafts().count();
    let line = line_at(&file.body, start);
    file.marks.push(confed_converter::Mark {
        id: MarkId::New,
        start,
        end: Some(end),
        text: anchor.to_string(),
        note: body.to_string(),
        line,
    });
    write_atomic(&path, &file.render()?)?;

    // Read back: a mark that did not take goes to the sidecar instead (ADR-0021#d130)
    let written = std::fs::read_to_string(&path)
        .ok()
        .and_then(|c| confed_core::frontmatter::parse(&c, &path.to_string_lossy()).ok())
        .is_some_and(|f| f.drafts().count() == before + 1);
    if !written {
        write_atomic(&path, &original)?;
        return Ok(None);
    }
    Ok(Some((path, line)))
}

fn locate_anchor(
    file: &MarkdownFile,
    text: &str,
    occurrence: Option<usize>,
) -> Result<(usize, usize)> {
    let body = &file.body;
    let found: Vec<usize> = body.match_indices(text).map(|(i, _)| i).collect();
    if found.is_empty() {
        return Err(ConfedError::NotFound(format!(
            "the text \"{text}\" does not appear in the page file; copy the exact wording \
             from the page body"
        )));
    }
    let start = match (occurrence, found.as_slice()) {
        (None, [only]) => *only,
        (Some(n), _) => {
            let picked = n.checked_sub(1).and_then(|i| found.get(i));
            *picked.ok_or_else(|| {
                ConfedError::usage(format!(
                    "--occurrence {n} is out of range: the text appears {} time(s)",
                    found.len()
                ))
            })?
        }
        (None, _) => {
            let lines: Vec<String> = found
                .iter()
                .enumerate()
                .map(|(i, &at)| format!("{}: line {}", i + 1, line_at(body, at)))
                .collect();
            return Err(ConfedError::usage_with_hint(
                format!(
                    "the text \"{text}\" appears {} times ({})",
                    found.len(),
                    lines.join(", ")
                ),
                "pick one with --occurrence N, or include more surrounding words",
            ));
        }
    };
    Ok((start, start + text.len()))
}

fn line_at(text: &str, offset: usize) -> usize {
    let newlines = text.bytes().take(offset).filter(|b| *b == b'\n').count();
    newlines + 1
}

fn check_anchor(
    ctx: &Context,
    page_id: &str,
    anchor: &str,
    occurrence: Option<usize>,
) -> Result<confed_api::InlineAnchor> {
    let ws = ctx.workspace()?;
    let record = ws
        .state()
        .get_page(page_id)?
        .ok_or_else(|| ConfedError::NotFound(format!("no page {page_id}")))?;
    let local = std::fs::read_to_string(ws.absolute(&record.local_path))
        .ok()
        .and_then(|c| confed_core::frontmatter::parse(&c, &record.local_path).ok())
        .map(|f| f.body);
    confed_core::sync::server_selection(
        &record.storage_body,
        anchor,
        occurrence,
        local.as_deref(),
        &record.local_path,
    )
}

fn posted_details(ctx: &Context, page_id: &str, ids: &[String]) -> Result<serde_json::Value> {
    let ws = ctx.workspace()?;
    let mut records = ws.state().page_comments(page_id)?;
    // A comment may sit on another page than the one asked about (ADR-0021#d143)
    for page in ws.state().all_pages()? {
        if page.page_id != page_id {
            records.extend(ws.state().page_comments(&page.page_id)?);
        }
    }
    Ok(ids
        .iter()
        .map(|id| {
            let record = records.iter().find(|r| &r.comment_id == id);
            let anchor: Option<confed_api::InlineAnchor> = record
                .and_then(|r| r.anchor.as_deref())
                .and_then(|a| serde_json::from_str(a).ok());
            json!({
                "id": id,
                "page_id": record.map(|r| r.page_id.as_str()),
                "kind": record.map(|r| r.kind.as_str()),
                "reply_to": record.and_then(|r| r.parent_comment_id.as_deref()),
                "anchor": anchor.as_ref().map(|a| a.text.as_str()),
                "marker_ref": anchor.as_ref().and_then(|a| a.marker_ref.as_deref()),
            })
        })
        .collect())
}

fn page_of_comment(ctx: &Context, comment_id: &str) -> Result<String> {
    let ws = ctx.workspace()?;
    for record in ws.state().all_pages()? {
        if ws
            .state()
            .page_comments(&record.page_id)?
            .iter()
            .any(|c| c.comment_id == comment_id)
        {
            return Ok(record.page_id);
        }
    }
    Err(ConfedError::NotFound(format!("no comment {comment_id}")))
}
