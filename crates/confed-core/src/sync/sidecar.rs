use super::files::write_atomic;
use crate::attachments;
use crate::error::Result;
use crate::frontmatter::AttachmentRef;
use crate::state::{AttachmentRecord, PageRecord};
use crate::workspace::Workspace;
use std::path::Path;

#[derive(Default)]
pub(super) struct AttachmentSync {
    pub(super) downloaded: usize,
    pub(super) removed: usize,
    pub(super) changed: bool,
    pub(super) warnings: Vec<String>,
}

pub(super) fn needs_download(record: &AttachmentRecord, dest: &Path, reset: bool) -> bool {
    let Some(recorded) = record.sha256.as_deref().filter(|_| record.downloaded) else {
        return true;
    };
    // Once downloaded, a difference on disk is local work: only a reset undoes it (ADR-0021#d91)
    reset && attachments::file_sha256(dest).ok().as_deref() != Some(recorded)
}

pub(super) fn is_our_copy(record: &AttachmentRecord, dest: &Path) -> bool {
    record.sha256.is_some()
        && attachments::file_sha256(dest).ok().as_deref() == record.sha256.as_deref()
}

pub(super) fn would_download(
    record: &AttachmentRecord,
    dest: &Path,
    reset: bool,
    discard: bool,
) -> bool {
    needs_download(record, dest, reset) && (discard || !dest.exists() || is_our_copy(record, dest))
}

pub(super) fn listed_attachments(ws: &Workspace, page_path: &str) -> Option<Vec<AttachmentRef>> {
    let content = std::fs::read_to_string(ws.absolute(page_path)).ok()?;
    let file = crate::frontmatter::parse(&content, page_path).ok()?;
    Some(file.frontmatter.managed?.attachments)
}

pub(super) fn same_refs(a: &[AttachmentRef], b: &[AttachmentRef]) -> bool {
    let key = |refs: &[AttachmentRef]| {
        let mut keys: Vec<_> = refs
            .iter()
            .map(|r| (r.id.clone(), r.file.clone()))
            .collect();
        keys.sort();
        keys
    };
    key(a) == key(b)
}

pub(super) fn write_attachment_refs(
    ws: &Workspace,
    page_id: &str,
    page_path: &str,
) -> Result<bool> {
    let abs = ws.absolute(page_path);
    let Ok(content) = std::fs::read_to_string(&abs) else {
        return Ok(false);
    };
    let Ok(mut file) = crate::frontmatter::parse(&content, page_path) else {
        return Ok(false);
    };
    let Some(managed) = file.frontmatter.managed.as_mut() else {
        return Ok(false);
    };
    let refs = attachments::to_refs(&ws.state().page_attachments(page_id)?);
    if managed.attachments == refs {
        return Ok(false);
    }
    let relisted = !same_refs(&managed.attachments, &refs);
    managed.attachments = refs;

    let Some((_, body)) = crate::frontmatter::split(&content) else {
        return Ok(false);
    };
    write_atomic(&abs, &format!("{}\n{body}", file.render_frontmatter()?))?;
    Ok(relisted)
}

pub(super) fn missing_comment_attachments(
    ws: &Workspace,
    page: &PageRecord,
) -> Result<Vec<String>> {
    let comments = ws.state().page_comments(&page.page_id)?;
    if comments.is_empty() {
        return Ok(Vec::new());
    }
    let attached = ws.state().page_attachments(&page.page_id)?;
    let mut out = Vec::new();
    for comment in &comments {
        let Some(storage) = comment.body_storage.as_deref() else {
            continue;
        };
        for file in confed_converter::attachment_references(storage) {
            if !attached.iter().any(|a| a.filename == file) {
                // A file dropped into a comment is the comment's, not the page's (SPEC-0002#s40)
                out.push(format!(
                    "{}: comment {} references {file}, which is not among the page's \
                     attachments (deleted from the page since, or — on Cloud — a file \
                     dropped into the comment, which belongs to the comment and is not \
                     downloaded)",
                    page.local_path, comment.comment_id
                ));
            }
        }
    }
    Ok(out)
}
