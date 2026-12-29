//! Sending local changes: plan what differs from the base, apply it page by
//! page, and advance the base to what the server confirmed.

use super::*;

/// Prefix of the `meta` key that records a page create in flight, by path.
pub(super) const PENDING_CREATE: &str = "pending_create:";

/// What a push recorded before asking the server to create a page.
#[derive(Serialize, serde::Deserialize)]
pub(super) struct SentCreate {
    pub(super) title: String,
    pub(super) parent_id: Option<String>,
    /// [`MarkdownFile::content_hash`] of the file as it was sent.
    pub(super) content_hash: String,
    /// Hash of the storage body sent, laid out by `pretty::minify` so a
    /// server that re-spaces it still matches. Absent in records written by
    /// confed 0.18 and 0.19.
    #[serde(default)]
    pub(super) storage_hash: Option<String>,
    /// When the create was sent.
    #[serde(default)]
    pub(super) sent_at: Option<String>,
}

/// How far a server's clock may trail confed's when telling a page created
/// by the lost request from one that was there before it.
const CLOCK_SKEW_MINUTES: i64 = 10;

/// Whether `page`, found by title and parent where a lost create would
/// have put it, is that create's page and not one somebody else made. Its
/// body says so, or — for a server that rewrites bodies on save — it is
/// untouched since it was made, by this user, no earlier than the request.
fn is_the_lost_create(page: &Page, sent: &SentCreate, me: Option<&str>) -> bool {
    if sent.storage_hash.as_deref()
        == Some(hash_str(&confed_converter::pretty::minify(&page.body_storage)).as_str())
    {
        return true;
    }
    let summary = &page.summary;
    let made_after = match (&sent.sent_at, &summary.created_at) {
        (Some(sent), Some(created)) => {
            match (
                chrono::DateTime::parse_from_rfc3339(sent),
                chrono::DateTime::parse_from_rfc3339(created),
            ) {
                (Ok(sent), Ok(created)) => {
                    created >= sent - chrono::Duration::minutes(CLOCK_SKEW_MINUTES)
                }
                _ => false,
            }
        }
        _ => false,
    };
    summary.version == 1 && made_after && me.is_some() && summary.author.as_deref() == me
}

#[derive(Clone, Debug, Default)]
pub struct PushOptions {
    pub scope: Vec<String>,
    pub dry_run: bool,
    /// Deletions are skipped unless this is set: an accidental `rm -rf` must not
    /// silently delete a Confluence subtree.
    pub allow_delete: bool,
    /// Allow attachment deletions without allowing page deletions, so
    /// `confed attach --rm --push` cannot take the page down with the file.
    pub allow_attachment_delete: bool,
    pub message: Option<String>,
    pub with_attachments: bool,
    pub with_comments: bool,
    /// Only comment work — no page bodies, no attachments — and, with a
    /// scope, only for those pages. What the `comment … --push` shortcuts use.
    pub comments_only: bool,
    /// With `dry_run`: report the storage each page body and comment would be
    /// sent as, so a conversion can be checked before it reaches the server.
    pub show_storage: bool,
    /// Upload an empty file over an attachment that has content. Without it
    /// such an upload is held back: it is almost never meant.
    pub allow_empty: bool,
    /// Push this one attachment change — the sidecar path of the file — and
    /// nothing else: no page edits, no other attachment, no comment work.
    /// What `confed attach --rm --push` uses.
    pub only_attachment: Option<String>,
}

impl PushOptions {
    pub(super) fn deletes_attachments(&self) -> bool {
        self.allow_delete || self.allow_attachment_delete
    }

    /// Whether a page is in this push's scope (an empty scope is everything).
    pub(super) fn covers(&self, page_id: &str, path: &str) -> bool {
        self.scope.is_empty()
            || self
                .scope
                .iter()
                .any(|s| s == page_id || path_matches(s, path))
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct PushOp {
    pub page_id: Option<String>,
    pub path: String,
    pub title: String,
    pub kind: PushKind,
    /// Which aspects change: any of `body`, `title`, `labels`, `parent`.
    pub ops: Vec<String>,
    pub base_version: Option<u32>,
    pub remote_version: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PushKind {
    Create,
    Update,
    Delete,
}

/// One attachment change a push would make.
#[derive(Clone, Debug, Serialize)]
pub struct AttachmentOp {
    pub page_id: String,
    /// Path of the page that owns it.
    pub path: String,
    /// Workspace-relative path of the file (`Team Handbook/.Onboarding/plan.pdf`),
    /// as push reports it.
    pub file: String,
    pub filename: String,
    /// The server's id, for everything but a first upload.
    pub attachment_id: Option<String>,
    pub kind: AttachmentOpKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AttachmentOpKind {
    Upload,
    Reupload,
    Delete,
}

/// Why an attachment deletion did not happen — said out loud, because a silent
/// no-op reads as a success.
pub(super) fn blocked_attachment(op: &AttachmentOp) -> BlockedPage {
    BlockedPage {
        page_id: op.page_id.clone(),
        path: op.file.clone(),
        reason: "attachment is gone locally; pass --allow-delete to remove it on the server".into(),
        kind: Blocked::NeedsAllowDelete,
    }
}

impl std::fmt::Display for AttachmentOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let verb = match self.kind {
            AttachmentOpKind::Upload => "upload",
            AttachmentOpKind::Reupload => "reupload",
            AttachmentOpKind::Delete => "delete",
        };
        write!(f, "{verb:<8} {}", self.file)
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct PushPlan {
    pub ops: Vec<PushOp>,
    pub skipped: Vec<BlockedPage>,
    pub attachment_ops: Vec<AttachmentOp>,
    pub comment_ops: Vec<String>,
    /// Comment work that cannot be sent: its page is gone from the server, as
    /// of the last fetch. The push would report the same under `failed`.
    pub comment_failures: Vec<FailedPage>,
}

impl PushPlan {
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty() && self.attachment_ops.is_empty() && self.comment_ops.is_empty()
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct PushOutcome {
    /// Stopped by Ctrl-C: what is listed was done, and the rest is left for
    /// the next run. Only in the JSON when true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    pub pushed: Vec<PageChange>,
    pub created: Vec<PageChange>,
    pub deleted: Vec<PageChange>,
    pub attachments_uploaded: Vec<String>,
    pub attachments_deleted: Vec<String>,
    /// New top-level comments, page and inline.
    pub comments_added: Vec<String>,
    /// Replies posted, to either kind of thread.
    #[serde(default)]
    pub replies_added: Vec<String>,
    /// Threads resolved.
    #[serde(default)]
    pub comments_resolved: Vec<String>,
    /// With `--dry-run --show-storage`: what each page body and comment would be
    /// sent as.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub storage: Vec<StoragePreview>,
    /// Comment work a dry run found; a real push reports ids in `comments_added`,
    /// `replies_added` and `comments_resolved`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub comments_pending: Vec<String>,
    pub skipped: Vec<BlockedPage>,
    /// The pages among `skipped` whose `parent_id` names a page in another
    /// space: a move between spaces, which only `confed instance mv` makes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cross_space: Vec<BlockedPage>,
    pub failed: Vec<FailedPage>,
    pub dry_run: bool,
    /// What the caller should know, such as a page whose body went up — or
    /// would — regenerated whole rather than patched block by block.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// A dry run's blocks that the edit regenerates and that hold what their
    /// Markdown cannot spell — a coloured span, column widths — which the push
    /// would drop. One entry per block.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub losses: Vec<BlockLoss>,
    /// Everything above, once per page: what happened to it, its files
    /// included. Filled in last, from the lists above, which stay as they are.
    pub pages: Vec<PageReport>,
}

/// One regenerated block, and what it will lose.
#[derive(Clone, Debug, Serialize)]
pub struct BlockLoss {
    pub path: String,
    /// 1-based line of the block in the page's file.
    pub line: usize,
    pub what: Vec<String>,
}

/// What a push did — or, in a dry run, would do — to one page.
#[derive(Clone, Debug, Default, Serialize)]
pub struct PageReport {
    pub path: String,
    /// Absent for a page a dry run would create.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub page_id: String,
    /// `create`, `body`, `title`, `labels`, `parent`, `delete`; empty when only
    /// its files or comments changed.
    pub ops: Vec<String>,
    pub from_version: Option<u32>,
    pub to_version: Option<u32>,
    #[serde(skip_serializing_if = "AttachmentReport::is_empty")]
    pub attachments: AttachmentReport,
    /// Why the page, or one of its files, was held back.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
    /// What the server refused.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<String>,
}

/// A page's files in a push, by file name.
#[derive(Clone, Debug, Default, Serialize)]
pub struct AttachmentReport {
    pub uploaded: Vec<String>,
    pub deleted: Vec<String>,
}

impl AttachmentReport {
    fn is_empty(&self) -> bool {
        self.uploaded.is_empty() && self.deleted.is_empty()
    }
}

impl PushOutcome {
    /// Gather the lists into [`Self::pages`]: one entry per page they name.
    fn by_page(mut self) -> Self {
        let mut pages: Vec<PageReport> = Vec::new();
        fn entry<'a>(
            pages: &'a mut Vec<PageReport>,
            path: &str,
            page_id: &str,
        ) -> &'a mut PageReport {
            let at = pages
                .iter()
                .position(|p| p.path == path || (!page_id.is_empty() && p.page_id == page_id));
            let at = at.unwrap_or_else(|| {
                pages.push(PageReport {
                    path: path.to_string(),
                    page_id: page_id.to_string(),
                    ..Default::default()
                });
                pages.len() - 1
            });
            &mut pages[at]
        }
        for (change, create) in self
            .created
            .iter()
            .map(|c| (c, true))
            .chain(self.pushed.iter().map(|c| (c, false)))
            .chain(self.deleted.iter().map(|c| (c, false)))
        {
            let page = entry(&mut pages, &change.path, &change.page_id);
            if create {
                page.ops.push("create".into());
            }
            page.ops.extend(
                change
                    .ops
                    .iter()
                    .filter(|o| !(create && *o == "body"))
                    .cloned(),
            );
            page.from_version = change.from_version;
            page.to_version = change.to_version;
        }
        let owner = |file: &str| -> Option<(String, String)> {
            let (dir, name) = file.rsplit_once('/')?;
            let page = match dir.rsplit_once('/') {
                Some((parent, sidecar)) => format!("{parent}/{}.md", sidecar.strip_prefix('.')?),
                None => format!("{}.md", dir.strip_prefix('.')?),
            };
            Some((page, name.to_string()))
        };
        for file in &self.attachments_uploaded {
            if let Some((path, name)) = owner(file) {
                entry(&mut pages, &path, "").attachments.uploaded.push(name);
            }
        }
        for file in &self.attachments_deleted {
            if let Some((path, name)) = owner(file) {
                entry(&mut pages, &path, "").attachments.deleted.push(name);
            }
        }
        for blocked in &self.skipped {
            let path = owner(&blocked.path)
                .map(|(p, _)| p)
                .unwrap_or_else(|| blocked.path.clone());
            let path = if blocked.path.ends_with(".md") {
                blocked.path.clone()
            } else {
                path
            };
            entry(&mut pages, &path, &blocked.page_id)
                .skipped
                .push(blocked.reason.clone());
        }
        for failed in &self.failed {
            // Comment failures name the page by id and title only.
            let path = if failed.path.is_empty() {
                &failed.title
            } else {
                &failed.path
            };
            entry(&mut pages, path, &failed.page_id)
                .failed
                .push(failed.error.clone());
        }
        pages.sort_by(|a, b| a.path.cmp(&b.path));
        self.pages = pages;
        self
    }
}

/// The storage a push would send for one page body or comment.
#[derive(Clone, Debug, Serialize)]
pub struct StoragePreview {
    pub page_id: String,
    pub path: String,
    /// `page`, `comment`, `inline comment on "…"` or `reply to <id>`.
    pub what: String,
    pub storage: String,
}

/// What a push did with comments.
#[derive(Default)]
pub(super) struct CommentWork {
    pub(super) added: Vec<String>,
    pub(super) replies: Vec<String>,
    pub(super) resolved: Vec<String>,
    pub(super) failed: Vec<FailedPage>,
}

// ------------------------------------------------------------ the engine ----

/// Refuse to post a body draft whose paragraph has unpushed edits: Confluence
/// checks the selection against its own copy, which does not have them.
pub(super) fn refuse_unpushed_block(
    ws: &Workspace,
    base: &PageRecord,
    body: &str,
    start: usize,
    end: usize,
    path: &str,
) -> Result<()> {
    let block_start = body[..start].rfind("\n\n").map_or(0, |i| i + 2);
    let block_end = body[end..].find("\n\n").map_or(body.len(), |i| end + i);
    let block = body[block_start..block_end].trim();
    let base_md = comparable_markdown(&base.storage_body, &page_convert_options(ws, path)?)?;
    if block.is_empty() || base_md.contains(block) {
        return Ok(());
    }
    let line = body[..start].matches('\n').count() + 1;
    Err(ConfedError::state_with_hint(
        format!("{path}: line {line}: the paragraph with the new comment has unpushed edits"),
        "push the page first (`confed push`), then the comment; Confluence checks the \
         selection against its own copy of the page",
    ))
}

/// The relative `.md` destinations of the plain links in `storage`: what the
/// converter could not make a page link.
fn raw_md_links(storage: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = storage;
    while let Some(at) = rest.find("<a href=\"") {
        let tail = &rest[at + "<a href=\"".len()..];
        let Some(end) = tail.find('"') else { break };
        let href = tail[..end]
            .replace("&quot;", "\"")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&");
        let target = href.split('#').next().unwrap_or_default();
        if !href.contains("://") && !href.starts_with("mailto:") && target.ends_with(".md") {
            out.push(href);
        }
        rest = &tail[end..];
    }
    out
}

/// Whether a relative `.md` link from `page_path` names a file there.
fn md_target_exists(ws: &Workspace, page_path: &str, link: &str) -> bool {
    let target = link.split('#').next().unwrap_or_default();
    let target = percent_encoding::percent_decode_str(target)
        .decode_utf8()
        .map(|t| t.into_owned())
        .unwrap_or_else(|_| target.to_string());
    let dir = page_path.rsplit_once('/').map_or("", |(d, _)| d);
    let joined = if dir.is_empty() {
        target
    } else {
        format!("{dir}/{target}")
    };
    paths::checked_relative(&joined).is_ok_and(|p| ws.absolute(&p).is_file())
}

/// The plain `.md` links in `storage` that name no file in the workspace.
fn dead_md_links(ws: &Workspace, page_path: &str, storage: &str) -> Vec<String> {
    raw_md_links(storage)
        .into_iter()
        .filter(|l| !md_target_exists(ws, page_path, l))
        .collect()
}

/// Confluence cannot store a label with whitespace in it: Cloud splits it in
/// two, and the file would keep a label the page does not have. Refused
/// before anything is sent (exit 2), naming the label and the file.
fn refuse_labels_with_spaces(ws: &Workspace, plan: &PushPlan) -> Result<()> {
    for op in &plan.ops {
        let sends_labels = op.kind == PushKind::Create || op.ops.iter().any(|o| o == "labels");
        if !sends_labels {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(ws.absolute(&op.path)) else {
            continue;
        };
        let Ok(file) = crate::frontmatter::parse(&text, &op.path) else {
            continue;
        };
        if let Some(label) = file
            .frontmatter
            .labels
            .iter()
            .find(|l| l.trim().contains(char::is_whitespace))
        {
            return Err(ConfedError::usage_with_hint(
                format!(
                    "{}: the label \"{label}\" has a space in it, which Confluence cannot store",
                    op.path
                ),
                format!(
                    "use one word, e.g. \"{}\"",
                    label.split_whitespace().collect::<Vec<_>>().join("-")
                ),
            ));
        }
    }
    Ok(())
}

impl SyncEngine {
    /// Work out what `push` would do, without touching the server.
    pub fn plan_push(&self, ws: &Workspace, opts: &PushOptions) -> Result<PushPlan> {
        let (files, _) = worktree::read_working_files(ws)?;
        let base = ws.state().all_pages()?;
        let remote = ws.state().all_remote()?;
        let statuses = worktree::compute_status(&files, &base, &remote);
        let remote_by_id: HashMap<&str, &RemotePage> =
            remote.iter().map(|r| (r.page_id.as_str(), r)).collect();

        let unmatched = unmatched_scope(
            &opts.scope,
            statuses
                .iter()
                .map(|s| (s.page_id.as_deref().unwrap_or_default(), s.path.as_str())),
        );
        if !unmatched.is_empty() {
            return Err(no_page_matches(&unmatched));
        }

        let mut plan = PushPlan::default();
        for status in &statuses {
            if !opts.scope.is_empty()
                && !opts.scope.iter().any(|s| {
                    Some(s.as_str()) == status.page_id.as_deref() || path_matches(s, &status.path)
                })
            {
                continue;
            }
            // Checked before `has_local_work`, which excludes conflicted pages:
            // a conflict must be reported to the user, not silently dropped.
            if status.state == PageState::Conflicted {
                plan.skipped.push(BlockedPage {
                    page_id: status.page_id.clone().unwrap_or_default(),
                    path: status.path.clone(),
                    reason: "unresolved merge conflict; run `confed resolve` first".into(),
                    kind: Blocked::Conflicted,
                });
                continue;
            }

            if !status.state.has_local_work() {
                continue;
            }
            // Whatever the recorded state, a body that still holds a conflict
            // hunk is not uploaded: a hand edit after `confed resolve` that
            // left the markers behind would otherwise publish them.
            if files
                .iter()
                .find(|f| f.path == status.path)
                .is_some_and(|f| crate::merge::has_conflict_hunk(&f.file.body))
            {
                plan.skipped.push(BlockedPage {
                    page_id: status.page_id.clone().unwrap_or_default(),
                    path: status.path.clone(),
                    reason: "the file still has conflict markers; resolve them first".into(),
                    kind: Blocked::Conflicted,
                });
                continue;
            }
            if !status.tampering.is_empty() {
                let fields: Vec<&str> = status.tampering.iter().map(|t| t.field).collect();
                plan.skipped.push(BlockedPage {
                    page_id: status.page_id.clone().unwrap_or_default(),
                    path: status.path.clone(),
                    reason: format!(
                        "tool-managed frontmatter was edited ({}); run `confed pull --force` on this page",
                        fields.join(", ")
                    ),
                    kind: Blocked::LocalWork,
                });
                continue;
            }

            // Optimistic concurrency: refuse when the remote moved past our base.
            if let (Some(page_id), Some(base_version)) = (&status.page_id, status.base_version) {
                if let Some(remote) = remote_by_id.get(page_id.as_str()) {
                    if remote.version > base_version && !remote.deleted {
                        plan.skipped.push(BlockedPage {
                            page_id: page_id.clone(),
                            path: status.path.clone(),
                            reason: format!(
                                "remote is at version {} but this file is based on {}; run `confed pull`",
                                remote.version, base_version
                            ),
                            kind: Blocked::Stale,
                        });
                        continue;
                    }
                }
            }

            match status.state {
                PageState::LocalNew => plan.ops.push(PushOp {
                    page_id: None,
                    path: status.path.clone(),
                    title: status.title.clone(),
                    kind: PushKind::Create,
                    ops: vec!["body".into()],
                    base_version: None,
                    remote_version: None,
                }),
                PageState::LocalDeleted => {
                    if opts.allow_delete {
                        plan.ops.push(PushOp {
                            page_id: status.page_id.clone(),
                            path: status.path.clone(),
                            title: status.title.clone(),
                            kind: PushKind::Delete,
                            ops: vec!["delete".into()],
                            base_version: status.base_version,
                            remote_version: status.remote_version,
                        });
                    } else {
                        plan.skipped.push(BlockedPage {
                            page_id: status.page_id.clone().unwrap_or_default(),
                            path: status.path.clone(),
                            reason:
                                "deleted locally; pass --allow-delete to delete it on the server"
                                    .into(),
                            kind: Blocked::NeedsAllowDelete,
                        });
                    }
                }
                _ => {
                    let mut ops = Vec::new();
                    // A change of labels alone leaves the body as it was: no
                    // body goes up for it, and no version is saved. (A title or
                    // parent change still sends the body: Cloud's page update
                    // wants one.)
                    let metadata_only = status.field_changes.labels
                        && !status.field_changes.title
                        && !status.field_changes.parent
                        && status.page_id.as_deref().is_some_and(|id| {
                            let base = base.iter().find(|b| b.page_id == id);
                            let file = files.iter().find(|f| f.path == status.path);
                            matches!((base, file), (Some(b), Some(f)) if f.file.body_matches(b))
                        });
                    if status.local_dirty && !metadata_only {
                        ops.push("body".to_string());
                    }
                    if status.field_changes.title {
                        ops.push("title".to_string());
                    }
                    if status.field_changes.labels {
                        ops.push("labels".to_string());
                    }
                    if status.field_changes.parent {
                        ops.push("parent".to_string());
                    }
                    if ops.is_empty() {
                        continue;
                    }
                    plan.ops.push(PushOp {
                        page_id: status.page_id.clone(),
                        path: status.path.clone(),
                        title: status.title.clone(),
                        kind: PushKind::Update,
                        ops,
                        base_version: status.base_version,
                        remote_version: status.remote_version,
                    });
                }
            }
        }

        // Creates run parent-first (shallower paths sort first); deletes run
        // child-first so a parent is never removed out from under its children.
        plan.ops.sort_by_key(|op| {
            let depth = op.path.matches('/').count();
            match op.kind {
                PushKind::Create => (0, depth as i64),
                PushKind::Update => (1, depth as i64),
                PushKind::Delete => (2, -(depth as i64)),
            }
        });

        if opts.with_attachments {
            for status in &statuses {
                // A page this push creates has no id yet: its files are planned
                // under an empty one, which `push` fills in once the page
                // exists, so they go up with the push that creates it.
                let created = status.page_id.is_none()
                    && plan
                        .ops
                        .iter()
                        .any(|op| op.kind == PushKind::Create && op.path == status.path);
                let page_id = match &status.page_id {
                    Some(page_id) => page_id,
                    None if created => &String::new(),
                    None => continue,
                };
                // A page fetched but never written has no sidecar to scan.
                if status.path.is_empty() {
                    continue;
                }
                if !opts.scope.is_empty()
                    && !opts
                        .scope
                        .iter()
                        .any(|s| s == page_id || path_matches(s, &status.path))
                {
                    continue;
                }
                let sidecar_rel = paths::sidecar_for(&status.path);
                let sidecar = ws.absolute(&sidecar_rel);
                let (recorded, removed) = if created {
                    (Vec::new(), Vec::new())
                } else {
                    (
                        ws.state().page_attachments(page_id)?,
                        ws.state().removed_attachments(page_id)?,
                    )
                };
                for action in attachments::diff_attachments(&sidecar, &recorded)? {
                    let (kind, attachment_id) = match &action {
                        attachments::AttachmentAction::Unchanged { .. } => continue,
                        // Not a new file: the copy of an attachment deleted on
                        // the server, which a pull has yet to take away.
                        // Uploading it would quietly undo the deletion.
                        attachments::AttachmentAction::Upload { filename }
                            if removed.iter().any(|r| &r.filename == filename) =>
                        {
                            plan.skipped.push(BlockedPage {
                                page_id: page_id.clone(),
                                path: format!("{sidecar_rel}/{filename}"),
                                reason: "the attachment was deleted on the server; `confed pull` \
                                         removes this copy, or keeps it if it has changed"
                                    .into(),
                                kind: Blocked::Other,
                            });
                            continue;
                        }
                        attachments::AttachmentAction::Upload { .. } => {
                            (AttachmentOpKind::Upload, None)
                        }
                        attachments::AttachmentAction::Reupload { filename, .. }
                            if !opts.allow_empty
                                && attachments::file_size(&sidecar.join(filename)) == Some(0)
                                && recorded.iter().any(|r| {
                                    &r.filename == filename && r.file_size.unwrap_or(0) > 0
                                }) =>
                        {
                            plan.skipped.push(BlockedPage {
                                page_id: page_id.clone(),
                                path: format!("{sidecar_rel}/{filename}"),
                                reason: "the file is empty and the attachment is not; pass \
                                         --allow-empty to upload it anyway"
                                    .into(),
                                kind: Blocked::Other,
                            });
                            continue;
                        }
                        attachments::AttachmentAction::Reupload { attachment_id, .. } => {
                            (AttachmentOpKind::Reupload, Some(attachment_id.clone()))
                        }
                        attachments::AttachmentAction::Delete { attachment_id, .. } => {
                            (AttachmentOpKind::Delete, Some(attachment_id.clone()))
                        }
                    };
                    let filename = action.filename().to_string();
                    plan.attachment_ops.push(AttachmentOp {
                        page_id: page_id.clone(),
                        path: status.path.clone(),
                        file: format!("{sidecar_rel}/{filename}"),
                        filename,
                        attachment_id,
                        kind,
                    });
                }
            }
        }
        if opts.comments_only {
            plan.ops.clear();
            plan.attachment_ops.clear();
            plan.skipped.clear();
        }
        if let Some(file) = &opts.only_attachment {
            plan.ops.clear();
            plan.attachment_ops.retain(|a| &a.file == file);
            plan.skipped.retain(|s| &s.path == file);
        }
        if opts.with_comments {
            let gone: Vec<&str> = remote
                .iter()
                .filter(|r| r.deleted)
                .map(|r| r.page_id.as_str())
                .collect();
            for status in &statuses {
                let Some(page_id) = &status.page_id else {
                    continue;
                };
                if !opts.covers(page_id, &status.path) {
                    continue;
                }
                if gone.contains(&page_id.as_str()) || status.state == PageState::RemoteDeleted {
                    if pending_comment_work(ws, &status.path) > 0 {
                        plan.comment_failures.push(FailedPage {
                            page_id: page_id.clone(),
                            title: status.title.clone(),
                            error: deleted_page_message(&status.path),
                            path: String::new(),
                        });
                    }
                    continue;
                }
                let path = ws
                    .absolute(&paths::sidecar_for(&status.path))
                    .join(comments::COMMENTS_FILENAME);
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let sidecar = comments::parse(&text)?;
                for draft in sidecar.drafts() {
                    let chars = draft.body.trim().chars().count();
                    plan.comment_ops
                        .push(match (&draft.anchor, &draft.reply_to) {
                            (Some(anchor), _) if draft.kind == comments::SidecarKind::Inline => {
                                format!(
                                    "{page_id}: add inline comment on \"{}\"{} (comments.md)",
                                    anchor.text,
                                    anchor
                                        .match_index
                                        .map(|i| format!(", occurrence {}", i + 1))
                                        .unwrap_or_default()
                                )
                            }
                            (_, Some(parent)) => {
                                format!("{page_id}: reply to {parent} ({chars} chars)")
                            }
                            _ => format!("{page_id}: add comment ({chars} chars)"),
                        });
                }
                for id in &sidecar.resolve_requests {
                    plan.comment_ops.push(format!("{page_id}: resolve {id}"));
                }
            }
            for local in &files {
                let Some(page_id) = local.file.frontmatter.page_id() else {
                    continue;
                };
                if !opts.covers(page_id, &local.path)
                    || plan.comment_failures.iter().any(|f| f.page_id == page_id)
                {
                    continue;
                }
                if local.file.drafts().next().is_some() {
                    validate_drafts(&local.file, &local.path)?;
                }
                for draft in local.file.drafts() {
                    let Some((start, end)) = draft_span(&local.file.body, draft) else {
                        continue;
                    };
                    plan.comment_ops.push(format!(
                        "{page_id}: add inline comment on \"{}\" (line {})",
                        marks::plain_text(&local.file.body[start..end]).trim(),
                        draft.line
                    ));
                }
            }
        }

        Ok(plan)
    }

    /// Upload local changes.
    pub async fn push(&self, ws: &mut Workspace, opts: &PushOptions) -> Result<PushOutcome> {
        let mut plan = self.plan_push(ws, opts)?;
        refuse_labels_with_spaces(ws, &plan)?;
        let cross_space = self.refuse_other_space_parents(ws, &mut plan).await?;
        let mut outcome = PushOutcome {
            dry_run: opts.dry_run,
            skipped: plan.skipped.clone(),
            cross_space,
            ..Default::default()
        };

        if opts.dry_run {
            // A body that would go up regenerated whole is said in the dry run
            // too: it is what loses formatting in blocks nobody touched.
            for op in plan
                .ops
                .iter()
                .filter(|o| o.kind == PushKind::Update && o.ops.iter().any(|x| x == "body"))
            {
                let (Some(page_id), Ok(text)) =
                    (&op.page_id, std::fs::read_to_string(ws.absolute(&op.path)))
                else {
                    continue;
                };
                let (Ok(mut file), Some(base)) = (
                    crate::frontmatter::parse(&text, &op.path),
                    ws.state().get_page(page_id)?,
                ) else {
                    continue;
                };
                self.drop_foreign_marks(ws, page_id, &op.path, &mut file)?;
                let convert_opts = page_convert_options(ws, &op.path)?;
                self.warn_orphans(ws, &base, &op.path, &file, &convert_opts)?;
                let (body, opts) = self.upload_body(ws, &base, &op.path, &file, &convert_opts)?;
                let _ = self.build_storage(&base, &body, &opts);
                // What the blocks this edit regenerates hold that Markdown
                // cannot carry: said before it is lost, not found on the page.
                if let Ok(base_md) =
                    confed_converter::storage_to_markdown(&base.storage_body, &convert_opts)
                {
                    let losses = confed_converter::patch_losses(
                        &base.storage_body,
                        &base_md.block_map,
                        &base_md.markdown,
                        &file.marked_body(),
                        &convert_opts,
                    )
                    .unwrap_or_default();
                    // Lines of the file before its body: the frontmatter.
                    let head = crate::frontmatter::split(&text)
                        .map(|(_, body)| text[..text.len() - body.len()].lines().count())
                        .unwrap_or(0);
                    outcome
                        .losses
                        .extend(losses.into_iter().map(|loss| BlockLoss {
                            path: op.path.clone(),
                            line: head + loss.line,
                            what: loss.what,
                        }));
                }
            }
            outcome.warnings.extend(self.take_notes());
            for op in &plan.ops {
                let change = PageChange {
                    page_id: op.page_id.clone().unwrap_or_default(),
                    path: op.path.clone(),
                    title: op.title.clone(),
                    from_version: op.base_version,
                    // Labels alone save no version.
                    to_version: if op.ops.iter().all(|o| o == "labels") {
                        op.base_version
                    } else {
                        op.base_version.map(|v| v + 1)
                    },
                    ops: op.ops.clone(),
                    // A page to be created has nothing else to review but
                    // where it goes.
                    parent: (op.kind == PushKind::Create)
                        .then(|| self.planned_parent(ws, &op.path))
                        .transpose()?,
                };
                match op.kind {
                    PushKind::Create => outcome.created.push(change),
                    PushKind::Update => outcome.pushed.push(change),
                    PushKind::Delete => outcome.deleted.push(change),
                }
            }
            // A dry run that hides attachment and comment work is worse than no
            // dry run: it reads as a promise that nothing else will happen.
            for op in &plan.attachment_ops {
                match op.kind {
                    AttachmentOpKind::Upload | AttachmentOpKind::Reupload => {
                        outcome.attachments_uploaded.push(op.file.clone());
                    }
                    AttachmentOpKind::Delete if opts.deletes_attachments() => {
                        outcome.attachments_deleted.push(op.file.clone());
                    }
                    AttachmentOpKind::Delete => outcome.skipped.push(blocked_attachment(op)),
                }
            }
            self.warn_dead_links(ws, &plan.ops)?;
            outcome.warnings.extend(self.take_notes());
            outcome.comments_pending = plan.comment_ops.clone();
            outcome.failed.extend(plan.comment_failures.clone());
            if opts.show_storage {
                outcome.storage = self.storage_previews(ws, opts, &plan)?;
            }
            return Ok(outcome.by_page());
        }

        // New pages created during this run, so children can find their parent.
        let mut created_ids: HashMap<String, String> = HashMap::new();
        self.progress.stage("Pushing", Some(plan.ops.len()));

        for op in &plan.ops {
            if crate::interrupt::requested() {
                outcome.interrupted = true;
                break;
            }
            self.progress.item(&op.path);
            let result = self.apply_push_op(ws, op, opts, &mut created_ids).await;
            match result {
                Ok(Some(change)) => match op.kind {
                    PushKind::Create => outcome.created.push(change),
                    PushKind::Update => outcome.pushed.push(change),
                    PushKind::Delete => outcome.deleted.push(change),
                },
                Ok(None) => {}
                Err(e) => outcome.failed.push(FailedPage {
                    page_id: op.page_id.clone().unwrap_or_default(),
                    title: op.title.clone(),
                    error: e.to_string(),
                    path: op.path.clone(),
                }),
            }
        }

        if outcome.interrupted {
            // Pages already pushed are recorded; attachments and comments wait
            // for the next push, which plans them afresh.
            self.progress.finish();
            return Ok(outcome.by_page());
        }

        // A page created here that links to another created after it went up
        // with that link raw: now that the other exists, it is linked.
        self.relink_created(ws, &created_ids, opts, &mut outcome)
            .await?;
        let done: Vec<PushOp> = plan
            .ops
            .iter()
            .filter(|op| !outcome.failed.iter().any(|f| f.path == op.path))
            .cloned()
            .collect();
        self.warn_dead_links(ws, &done)?;

        // Attachments after page bodies: a body that references a new file is
        // uploaded first, so the reference is never dangling for long.
        if opts.with_attachments {
            // The files of a page created above take its new id; those of a
            // page whose create failed wait for the push that creates it.
            let ops: Vec<AttachmentOp> = plan
                .attachment_ops
                .iter()
                .filter_map(|op| {
                    if !op.page_id.is_empty() {
                        return Some(op.clone());
                    }
                    let page_id = created_ids.get(&op.path)?.clone();
                    Some(AttachmentOp {
                        page_id,
                        ..op.clone()
                    })
                })
                .collect();
            let uploaded = self.push_attachments(ws, opts, &ops, &mut outcome).await?;
            self.relist_attachments(ws, &ops, &outcome, &uploaded)
                .await?;
        }
        if opts.with_comments {
            let work = self.push_comments(ws, opts).await?;
            outcome.comments_added = work.added;
            outcome.replies_added = work.replies;
            outcome.comments_resolved = work.resolved;
            outcome.failed.extend(work.failed);
        }
        outcome.warnings.extend(self.take_notes());

        self.progress.finish();
        Ok(outcome.by_page())
    }

    /// Say, for each page whose body this push sends, which of its relative
    /// `.md` links reach no file: they go up as plain links, dead in
    /// Confluence.
    fn warn_dead_links(&self, ws: &Workspace, ops: &[PushOp]) -> Result<()> {
        for op in ops {
            let sends_body = op.kind == PushKind::Create || op.ops.iter().any(|o| o == "body");
            if !sends_body {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(ws.absolute(&op.path)) else {
                continue;
            };
            let Ok(file) = crate::frontmatter::parse(&text, &op.path) else {
                continue;
            };
            let opts = page_convert_options(ws, &op.path)?;
            let Ok(storage) = confed_converter::markdown_to_storage(&file.body, &opts) else {
                continue;
            };
            for link in dead_md_links(ws, &op.path, &storage) {
                self.note(format!(
                    "{}: the link to {link} reaches no page in this workspace; it goes up as a \
                     plain link, dead in Confluence",
                    op.path
                ));
            }
        }
        Ok(())
    }

    /// Pages created in this push whose bodies went up with a link to a page
    /// created after them, as a plain link: their bodies again, now that
    /// every page has an id — one more version, for those pages only.
    async fn relink_created(
        &self,
        ws: &mut Workspace,
        created: &HashMap<String, String>,
        opts: &PushOptions,
        outcome: &mut PushOutcome,
    ) -> Result<()> {
        for (path, page_id) in created {
            let Some(base) = ws.state().get_page(page_id)? else {
                continue;
            };
            if !raw_md_links(&base.storage_body)
                .iter()
                .any(|l| md_target_exists(ws, path, l))
            {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(ws.absolute(path)) else {
                continue;
            };
            let file = crate::frontmatter::parse(&text, path)?;
            let convert_opts = page_convert_options(ws, path)?;
            let storage = confed_converter::markdown_to_storage(&file.body, &convert_opts)?;
            if storage == base.storage_body {
                continue;
            }
            let updated = self
                .client
                .update_page(
                    &PageId::new(page_id),
                    &PageUpdate {
                        title: base.title.clone(),
                        body_storage: Some(storage),
                        version: base.version + 1,
                        parent_id: None,
                        status: None,
                        message: opts.message.clone(),
                    },
                )
                .await;
            match updated {
                Ok(mut updated) => {
                    updated.summary.author =
                        self.author_named(ws, updated.summary.author.take()).await?;
                    self.commit_page(ws, &updated, path, &file, None)?;
                    if let Some(change) = outcome.created.iter_mut().find(|c| &c.page_id == page_id)
                    {
                        change.to_version = Some(updated.summary.version);
                    }
                }
                Err(e) => self.note(format!(
                    "{path}: created, but its links to pages created after it could not be \
                     made page links ({}); push it again",
                    ConfedError::from(e)
                )),
            }
        }
        Ok(())
    }

    /// Take out of the plan every page whose `parent_id` names a page in
    /// another space, and return them.
    ///
    /// The server would either refuse such a parent or move the page — and
    /// everything under it — out of this space behind confed's back, leaving
    /// this workspace tracking pages it no longer has and the other one
    /// unaware of them. Moving between spaces is `confed instance mv`'s job. A
    /// parent this workspace knows is in this space by definition, so only an
    /// unknown one costs a request.
    pub(super) async fn refuse_other_space_parents(
        &self,
        ws: &Workspace,
        plan: &mut PushPlan,
    ) -> Result<Vec<BlockedPage>> {
        let mut refused = Vec::new();
        let mut kept = Vec::new();
        for op in std::mem::take(&mut plan.ops) {
            let wants_parent = match op.kind {
                PushKind::Update => op.ops.iter().any(|o| o == "parent"),
                PushKind::Create => true,
                PushKind::Delete => false,
            };
            let parent = if wants_parent {
                std::fs::read_to_string(ws.absolute(&op.path))
                    .ok()
                    .and_then(|text| crate::frontmatter::parse(&text, &op.path).ok())
                    .and_then(|file| file.frontmatter.parent_id)
            } else {
                None
            };
            let Some(parent) = parent else {
                kept.push(op);
                continue;
            };
            let known = ws.state().get_page(&parent)?.is_some()
                || ws.state().get_remote(&parent)?.is_some_and(|r| !r.deleted);
            if known {
                kept.push(op);
                continue;
            }
            let elsewhere = match self
                .client
                .get_page(&PageId::new(&parent), BodyFormat::Storage)
                .await
            {
                Ok(page)
                    if !page.summary.space_key.is_empty()
                        && page.summary.space_key != self.space.key =>
                {
                    Some(page.summary.space_key)
                }
                _ => None,
            };
            match elsewhere {
                Some(space) => {
                    let blocked = BlockedPage {
                        page_id: op.page_id.clone().unwrap_or_default(),
                        path: op.path.clone(),
                        reason: format!(
                            "parent_id {parent} is a page in space {space}, not {own}; a page \
                             moves to another space only with `confed instance mv \"{own}:{path}\" \
                             {parent}` from the instance root (a page id names the new parent)",
                            own = self.space.key,
                            path = op.path
                        ),
                        kind: Blocked::CrossSpace,
                    };
                    plan.skipped.push(blocked.clone());
                    refused.push(blocked);
                }
                None => kept.push(op),
            }
        }
        plan.ops = kept;
        Ok(refused)
    }

    /// Apply the attachment half of a plan: upload new and changed files, and
    /// delete the ones removed locally.
    ///
    /// This runs from the same plan `--dry-run` prints, so what a dry run
    /// promises and what a push does cannot drift apart. Returns the
    /// attachments as the server answered each upload.
    pub(super) async fn push_attachments(
        &self,
        ws: &mut Workspace,
        opts: &PushOptions,
        ops: &[AttachmentOp],
        outcome: &mut PushOutcome,
    ) -> Result<Vec<confed_api::Attachment>> {
        let mut uploaded = Vec::new();
        for op in ops {
            // One file's failure is reported with the pages', not raised: what
            // this push already sent must still reach the caller.
            match self.push_attachment(ws, opts, op, outcome).await {
                Ok(Some(attachment)) => uploaded.push(attachment),
                Ok(None) => {}
                Err(e) => outcome.failed.push(FailedPage {
                    page_id: op.page_id.clone(),
                    title: op.path.clone(),
                    error: format!("{}: {e}", op.file),
                    path: op.path.clone(),
                }),
            }
        }
        Ok(uploaded)
    }

    async fn push_attachment(
        &self,
        ws: &mut Workspace,
        opts: &PushOptions,
        op: &AttachmentOp,
        outcome: &mut PushOutcome,
    ) -> Result<Option<confed_api::Attachment>> {
        let page_id = PageId::new(&op.page_id);
        let sidecar = ws.absolute(&paths::sidecar_for(&op.path));
        let file = sidecar.join(&op.filename);

        match op.kind {
            AttachmentOpKind::Upload | AttachmentOpKind::Reupload => {
                let existing = op
                    .attachment_id
                    .as_deref()
                    .map(confed_api::AttachmentId::new);
                let attachment = self
                    .client
                    .upload_attachment(&page_id, &file, existing.as_ref())
                    .await?;

                ws.state().upsert_attachment(&AttachmentRecord {
                    attachment_id: attachment.id.0.clone(),
                    page_id: op.page_id.clone(),
                    filename: attachment.filename.clone(),
                    media_type: attachment.media_type.clone(),
                    file_size: attachments::file_size(&file),
                    version: attachment.version,
                    sha256: attachments::file_sha256(&file).ok(),
                    downloaded: true,
                })?;
                outcome.attachments_uploaded.push(op.file.clone());
                Ok(Some(attachment))
            }
            // Deleting an attachment removes content from the server, so it
            // follows the same explicit opt-in as deleting a page — and is
            // reported as skipped rather than dropped on the floor.
            AttachmentOpKind::Delete => {
                let Some(attachment_id) = &op.attachment_id else {
                    return Ok(None);
                };
                if !opts.deletes_attachments() {
                    outcome.skipped.push(blocked_attachment(op));
                    return Ok(None);
                }
                self.client
                    .delete_attachment(&confed_api::AttachmentId::new(attachment_id))
                    .await?;
                ws.state().delete_attachment(attachment_id)?;
                outcome.attachments_deleted.push(op.file.clone());
                Ok(None)
            }
        }
    }

    /// List the attachments of every page this push wrote to, and bring what
    /// each page file lists in line.
    ///
    /// A push is the one visit confed pays a page it believes is current: a
    /// file attached there by somebody else, or removed, changes nothing a
    /// later fetch would notice by the page's version — least of all on Data
    /// Center, where the push itself has just taken that version. New files
    /// are downloaded by the next pull; nothing in the sidecar is touched here.
    ///
    /// `uploaded` is what this push attached itself. A list that does not have
    /// one of those yet is behind, not saying it is gone.
    pub(super) async fn relist_attachments(
        &self,
        ws: &mut Workspace,
        attachment_ops: &[AttachmentOp],
        outcome: &PushOutcome,
        uploaded: &[confed_api::Attachment],
    ) -> Result<()> {
        let mut pages: Vec<(&str, &str)> = Vec::new();
        let written = outcome.pushed.iter().chain(&outcome.created);
        let attached = attachment_ops
            .iter()
            .filter(|op| {
                outcome.attachments_uploaded.contains(&op.file)
                    || outcome.attachments_deleted.contains(&op.file)
            })
            .map(|op| (op.page_id.as_str(), op.path.as_str()));
        for page in written
            .map(|c| (c.page_id.as_str(), c.path.as_str()))
            .chain(attached)
        {
            if !pages.contains(&page) {
                pages.push(page);
            }
        }
        for (page_id, path) in pages {
            match self.client.list_attachments(&PageId::new(page_id)).await {
                Ok(mut listed) => {
                    for own in uploaded.iter().filter(|a| a.page_id.0 == page_id) {
                        if !listed.iter().any(|a| a.id == own.id) {
                            listed.push(own.clone());
                        }
                    }
                    self.refresh_attachments(ws, page_id, &listed)?;
                }
                // Not worth failing a push that went through: the list is
                // owed, and the next fetch reads it.
                Err(e) => {
                    tracing::debug!(
                        target: "confed::sync",
                        page = %page_id, error = %e,
                        "could not list the page's attachments after the push"
                    );
                    ws.state()
                        .enqueue_fetch_also(page_id, &[Extra::Attachments.name()])?;
                }
            }
            write_attachment_refs(ws, page_id, path)?;
        }
        Ok(())
    }

    pub(super) async fn apply_push_op(
        &self,
        ws: &mut Workspace,
        op: &PushOp,
        opts: &PushOptions,
        created_ids: &mut HashMap<String, String>,
    ) -> Result<Option<PageChange>> {
        match op.kind {
            PushKind::Delete => {
                let Some(page_id) = &op.page_id else {
                    return Ok(None);
                };
                self.client.delete_page(&PageId::new(page_id)).await?;
                ws.state().atomically(|state| {
                    state.delete_page(page_id)?;
                    state.delete_remote(page_id)?;
                    state.log(
                        "push-delete",
                        Some(page_id),
                        op.base_version,
                        None,
                        "ok",
                        None,
                    )
                })?;
                Ok(Some(PageChange {
                    page_id: page_id.clone(),
                    path: op.path.clone(),
                    title: op.title.clone(),
                    from_version: op.base_version,
                    to_version: None,
                    ops: op.ops.clone(),
                    parent: None,
                }))
            }
            PushKind::Create => {
                let path = op.path.clone();
                let content = std::fs::read_to_string(ws.absolute(&path))
                    .map_err(|e| ConfedError::io(format!("reading {path}"), e))?;
                let file = crate::frontmatter::parse(&content, &path)?;

                let parent_id = self.resolve_parent(ws, &path, &file, created_ids)?;
                let journal = format!("{PENDING_CREATE}{path}");

                if let Some(found) = self
                    .find_lost_create(ws, &journal, parent_id.as_deref())
                    .await?
                {
                    let (mut page, sent) = found;
                    created_ids.insert(path.clone(), page.summary.id.0.clone());
                    page.summary.author = self.author_named(ws, page.summary.author.take()).await?;
                    self.commit_page(ws, &page, &path, &file, None)?;
                    // The base is what was sent. Should the file have changed
                    // since, that change is still owed, and shows as one.
                    if let Some(mut record) = ws.state().get_page(&page.summary.id.0)? {
                        record.markdown_hash = sent.content_hash;
                        ws.state().upsert_page(&record)?;
                    }
                    ws.state().delete_meta(&journal)?;
                    ws.state().log(
                        "push-create",
                        Some(&page.summary.id.0),
                        None,
                        Some(page.summary.version),
                        "ok",
                        Some("found the page an interrupted push had created"),
                    )?;
                    return Ok(Some(PageChange {
                        page_id: page.summary.id.0.clone(),
                        path,
                        title: page.summary.title.clone(),
                        from_version: None,
                        to_version: Some(page.summary.version),
                        ops: op.ops.clone(),
                        parent: None,
                    }));
                }

                let convert_opts = page_convert_options(ws, &path)?;
                let storage = confed_converter::markdown_to_storage(&file.body, &convert_opts)?;

                // Written before the request goes out, removed once its id is
                // in the file: whatever happens between — a lost answer, a
                // kill — the next push knows a page may already exist.
                let sent = SentCreate {
                    title: file.frontmatter.title.clone(),
                    parent_id: parent_id.clone(),
                    content_hash: file.content_hash(),
                    storage_hash: Some(hash_str(&confed_converter::pretty::minify(&storage))),
                    sent_at: Some(now()),
                };
                let record = serde_json::to_string(&sent).map_err(|e| {
                    ConfedError::state(format!("recording the create of {path}: {e}"))
                })?;
                ws.state().set_meta(&journal, &record)?;

                let created = self
                    .client
                    .create_page(&NewPage {
                        space: self.space.clone(),
                        title: file.frontmatter.title.clone(),
                        parent_id: parent_id.as_deref().map(PageId::new),
                        body_storage: storage,
                        labels: file.frontmatter.labels.clone(),
                    })
                    .await;
                let created = match created {
                    Ok(created) => created,
                    // No answer: the page may exist. The record stays for the
                    // next push to look for it.
                    Err(
                        e @ (confed_api::ApiError::Network { .. } | confed_api::ApiError::Io(_)),
                    ) => return Err(e.into()),
                    Err(e) => {
                        ws.state().delete_meta(&journal)?;
                        return Err(e.into());
                    }
                };

                created_ids.insert(path.clone(), created.summary.id.0.clone());
                let mut created = created;
                created.summary.author =
                    self.author_named(ws, created.summary.author.take()).await?;
                self.commit_page(ws, &created, &path, &file, None)?;
                ws.state().delete_meta(&journal)?;
                ws.state().log(
                    "push-create",
                    Some(&created.summary.id.0),
                    None,
                    Some(created.summary.version),
                    "ok",
                    None,
                )?;
                Ok(Some(PageChange {
                    page_id: created.summary.id.0.clone(),
                    path,
                    title: created.summary.title.clone(),
                    from_version: None,
                    to_version: Some(created.summary.version),
                    ops: op.ops.clone(),
                    parent: None,
                }))
            }
            PushKind::Update => {
                let Some(page_id) = op.page_id.clone() else {
                    return Ok(None);
                };
                let path = op.path.clone();
                // Markers somebody added since the base was recorded — on
                // Cloud with no new version to say so — are taken in first,
                // so the blocks this push copies carry them.
                if op.ops.iter().any(|o| o == "body") {
                    self.adopt_server_markers(ws, &page_id).await?;
                }
                let content = std::fs::read_to_string(ws.absolute(&path))
                    .map_err(|e| ConfedError::io(format!("reading {path}"), e))?;
                let file = crate::frontmatter::parse(&content, &path)?;
                let base_record = ws
                    .state()
                    .get_page(&page_id)?
                    .ok_or_else(|| ConfedError::state(format!("{path}: no base record")))?;

                // Labels alone are no new version: they are added and removed,
                // and the page is left at the version it has.
                if op.ops.iter().all(|o| o == "labels") {
                    return self
                        .push_labels_only(ws, op, &page_id, &file, &base_record)
                        .await;
                }

                let convert_opts = page_convert_options(ws, &path)?;
                let mut file = file;
                self.drop_foreign_marks(ws, &page_id, &path, &mut file)?;
                self.warn_orphans(ws, &base_record, &path, &file, &convert_opts)?;
                // The marked body: a regenerated block keeps its inline comment
                // markers, so an edit next to a thread does not orphan it.
                let body_storage = if op.ops.iter().any(|o| o == "body") {
                    let (body, opts) =
                        self.upload_body(ws, &base_record, &path, &file, &convert_opts)?;
                    Some(self.build_storage(&base_record, &body, &opts)?)
                } else {
                    None
                };

                let sent = body_storage.clone();
                let mut updated = self
                    .client
                    .update_page(
                        &PageId::new(&page_id),
                        &PageUpdate {
                            title: file.frontmatter.title.clone(),
                            body_storage,
                            version: base_record.version + 1,
                            parent_id: file
                                .frontmatter
                                .parent_id
                                .as_deref()
                                .filter(|_| op.ops.iter().any(|o| o == "parent"))
                                .map(PageId::new),
                            status: None,
                            message: opts.message.clone(),
                        },
                    )
                    .await?;

                // The page is updated: from here on the base must follow it,
                // whatever happens to the labels, or the next push would be
                // refused as stale against a version it made itself.
                let labels_failed = if op.ops.iter().any(|o| o == "labels") {
                    match self
                        .sync_labels(&page_id, &base_record.labels, &file.frontmatter.labels)
                        .await
                    {
                        Ok(()) => None,
                        Err(e) => {
                            let id = PageId::new(&page_id);
                            let now = self
                                .client
                                .get_labels(&id)
                                .await
                                .unwrap_or_else(|_| base_record.labels.clone());
                            Some((now, e))
                        }
                    }
                } else {
                    None
                };

                // `parent_id` taken out of the file: the page goes to the top
                // of the space. An update can only name a new parent, not
                // none, so it is moved beside a top-level page instead.
                if op.ops.iter().any(|o| o == "parent") && file.frontmatter.parent_id.is_none() {
                    self.move_to_top(ws, &page_id).await?;
                    updated.summary.parent_id = None;
                }
                updated.summary.author =
                    self.author_named(ws, updated.summary.author.take()).await?;

                self.commit_page(
                    ws,
                    &updated,
                    &path,
                    &file,
                    labels_failed.as_ref().map(|(now, _)| now.as_slice()),
                )?;
                if let Some(sent) = sent.filter(|sent| *sent != updated.body_storage) {
                    self.take_in_server_text(ws, &page_id, &path, &sent, &updated.body_storage)?;
                }
                if let Some((_, e)) = labels_failed {
                    ws.state().log(
                        "push-update",
                        Some(&page_id),
                        Some(base_record.version),
                        Some(updated.summary.version),
                        "labels-failed",
                        Some(&e.to_string()),
                    )?;
                    return Err(ConfedError::Other(format!(
                        "{path}: updated to version {}, but its labels could not be changed \
                         ({e}); the next push tries them again",
                        updated.summary.version
                    )));
                }
                ws.state().log(
                    "push-update",
                    Some(&page_id),
                    Some(base_record.version),
                    Some(updated.summary.version),
                    "ok",
                    Some(&op.ops.join(",")),
                )?;
                Ok(Some(PageChange {
                    page_id,
                    path,
                    title: updated.summary.title.clone(),
                    from_version: Some(base_record.version),
                    to_version: Some(updated.summary.version),
                    ops: op.ops.clone(),
                    parent: None,
                }))
            }
        }
    }

    /// Make `page_id` a top-level page, placed after the last top-level page
    /// this workspace knows of.
    async fn move_to_top(&self, ws: &Workspace, page_id: &str) -> Result<()> {
        // A page in a folder shows no parent page either; beside it is in it.
        let contained = super::fetch::contained_pages(ws)?;
        let mut top: Vec<RemotePage> = ws
            .state()
            .all_remote()?
            .into_iter()
            .filter(|r| !r.deleted && r.parent_id.is_none() && r.page_id != page_id)
            .filter(|r| !contained.contains(&r.page_id))
            .collect();
        top.sort_by(|a, b| {
            a.position
                .cmp(&b.position)
                .then_with(|| a.title.cmp(&b.title))
        });
        let Some(beside) = top.last() else {
            return Err(ConfedError::state(format!(
                "page {page_id}: no top-level page to place it beside; its body was pushed, \
                 its parent was not changed"
            )));
        };
        self.client
            .move_page_to(
                &PageId::new(page_id),
                confed_api::MovePosition::After,
                &PageId::new(&beside.page_id),
            )
            .await
            .map_err(|e| {
                ConfedError::Other(format!(
                    "page {page_id}: updated, but it could not be moved to the top of the space \
                     ({e}); the next push tries again"
                ))
            })?;
        Ok(())
    }

    /// Regenerate storage, patching only the blocks the user changed.
    pub(super) fn build_storage(
        &self,
        base: &PageRecord,
        new_body: &str,
        opts: &ConvertOptions,
    ) -> Result<String> {
        let base_md = confed_converter::storage_to_markdown(&base.storage_body, opts)?;
        let block_map: BlockMap = base
            .block_map
            .as_deref()
            .and_then(|json| serde_json::from_str(json).ok())
            .unwrap_or_else(|| base_md.block_map.clone());

        let patch = |map: &BlockMap| {
            confed_converter::markdown_to_storage_patched(
                &base.storage_body,
                map,
                &base_md.markdown,
                new_body,
                opts,
            )
        };
        let stale = |reason: String| -> Result<String> {
            // Falling back means the whole document is regenerated, so blocks
            // the user never touched may be rewritten. Say so rather than
            // silently reformatting the page.
            tracing::warn!(
                target: "confed::sync",
                page = %base.page_id, %reason,
                "block map unusable; regenerating the whole body"
            );
            self.note(format!(
                "{}: the whole body was regenerated, not only the blocks that changed \
                 ({reason}); formatting Markdown cannot carry may be lost in the others — \
                 `confed pull` first to avoid it",
                base.local_path
            ));
            Ok(confed_converter::markdown_to_storage(new_body, opts)?)
        };
        match patch(&block_map) {
            Ok(storage) => Ok(storage),
            // The map stored at pull no longer fits today's rendering of the
            // base — a linked page renamed, a mention now resolved, a newer
            // converter. The map of that rendering does, so patching is tried
            // with it before giving up on it.
            Err(confed_converter::ConvertError::StaleBlockMap(reason)) => {
                match patch(&base_md.block_map) {
                    Ok(storage) => Ok(storage),
                    Err(confed_converter::ConvertError::StaleBlockMap(_)) => stale(reason),
                    Err(e) => Err(e.into()),
                }
            }
            Err(e) => Err(e.into()),
        }
    }

    /// The body push builds a page's upload from, and the options to build it
    /// with: the file's body with every open inline comment marked — those the
    /// file shows where it shows them, and those it does not (marks switched
    /// off, a `pull --no-comments`, a mark deleted by hand) where their text
    /// is found again. Each regenerated block so keeps the markers its base
    /// carried; one whose text is gone is left out, which orphans its thread
    /// (`warn_orphans` says so), and one whose text cannot be told apart from
    /// other occurrences is said here.
    fn upload_body(
        &self,
        ws: &Workspace,
        base: &PageRecord,
        path: &str,
        file: &MarkdownFile,
        opts: &ConvertOptions,
    ) -> Result<(String, ConvertOptions)> {
        let mut opts = opts.clone();
        opts.inline_marks = super::inline_marks::inline_marks_for_upload(ws, &base.page_id)?;
        let mut placed = file.placed_marks();
        if opts.inline_marks.is_empty() {
            return Ok((file.marked_body(), opts));
        }
        let rendered = confed_converter::storage_to_markdown(&base.storage_body, &opts)?;
        let base_marks = confed_converter::marks::strip(&rendered.markdown);
        let shown: Vec<MarkId> = placed.iter().map(|m| m.id.clone()).collect();
        for mark in &base_marks.marks {
            let Some(end) = mark.end else { continue };
            if mark.id.is_new() || shown.contains(&mark.id) {
                continue;
            }
            let anchor = crate::reanchor::anchor_at(&base_marks.body, mark.start, end, None);
            let found = crate::reanchor::reanchor_from(&anchor, &base_marks.body, &file.body);
            let placeable = matches!(
                found.kind,
                crate::reanchor::MatchKind::Exact
                    | crate::reanchor::MatchKind::Unique
                    | crate::reanchor::MatchKind::ByContext
            );
            match found.offset.filter(|_| placeable) {
                Some(start) => placed.push(PlacedMark {
                    id: mark.id.clone(),
                    start,
                    end: start + anchor.text.len(),
                    note: mark.note.clone(),
                }),
                // Text gone altogether is `warn_orphans`'s to say.
                None if file.body.contains(&anchor.text) => self.note(format!(
                    "{path}: inline comment {} on \"{}\" will be orphaned: the occurrence \
                     of its text it was on is gone, or can no longer be told from the others",
                    mark.id.as_str(),
                    anchor.text
                )),
                None => {}
            }
        }
        Ok((confed_converter::marks::apply(&file.body, &placed), opts))
    }

    /// Take out of `file` the comment marks whose comment is not this page's —
    /// carried in with text pasted from another page — and say so. Uploaded,
    /// they would anchor nothing here, or the other page's thread.
    fn drop_foreign_marks(
        &self,
        ws: &Workspace,
        page_id: &str,
        path: &str,
        file: &mut MarkdownFile,
    ) -> Result<()> {
        let own: std::collections::HashSet<String> = ws
            .state()
            .page_comments(page_id)?
            .into_iter()
            .map(|c| c.comment_id)
            .collect();
        let mut foreign: Vec<String> = file
            .marks
            .iter()
            .filter_map(|m| match &m.id {
                MarkId::Comment(id) if !own.contains(id) => Some(id.clone()),
                _ => None,
            })
            .collect();
        if foreign.is_empty() {
            return Ok(());
        }
        foreign.sort();
        foreign.dedup();
        file.marks
            .retain(|m| !matches!(&m.id, MarkId::Comment(id) if foreign.contains(id)));
        let one = foreign.len() == 1;
        self.note(format!(
            "{path}: the comment mark{} {} belong{} to no comment of this page — text pasted \
             from another page brings its marks along — so {} not uploaded; the next pull \
             takes {} out of the file",
            if one { "" } else { "s" },
            foreign
                .iter()
                .map(|id| format!("`c {id}`"))
                .collect::<Vec<_>>()
                .join(", "),
            if one { "s" } else { "" },
            if one { "it is" } else { "they are" },
            if one { "it" } else { "them" },
        ));
        Ok(())
    }

    /// Say which open inline comments this edit leaves without their text:
    /// pushed, each would be orphaned on the server.
    fn warn_orphans(
        &self,
        ws: &Workspace,
        base: &PageRecord,
        path: &str,
        file: &MarkdownFile,
        opts: &ConvertOptions,
    ) -> Result<()> {
        let records = ws.state().page_comments(&base.page_id)?;
        let open: Vec<_> = super::inline_marks::live_inline(&records)
            .filter(|(_, anchor)| !anchor.orphaned && !anchor.text.trim().is_empty())
            .collect();
        if open.is_empty() {
            return Ok(());
        }
        let squash = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
        let now = squash(&confed_converter::marks::plain_text(&file.body));
        let before = confed_converter::storage_to_markdown(&base.storage_body, opts)
            .map(|c| squash(&confed_converter::marks::plain_text(&c.markdown)))
            .unwrap_or_default();
        for (record, anchor) in open {
            let text = squash(&anchor.text);
            if before.contains(&text) && !now.contains(&text) {
                self.note(format!(
                    "{path}: inline comment {} on \"{}\" will be orphaned: its text is no \
                     longer on the page",
                    record.comment_id, anchor.text
                ));
            }
        }
        Ok(())
    }

    /// Where a page a dry run would create goes: its `parent_id`, else the
    /// page of the folder it is in — tracked, or itself still to be created
    /// (then only its title is known) — else the top of the space.
    fn planned_parent(&self, ws: &Workspace, path: &str) -> Result<ParentRef> {
        let file = std::fs::read_to_string(ws.absolute(path))
            .ok()
            .and_then(|text| crate::frontmatter::parse(&text, path).ok());
        let title_of = |id: &str| -> Result<Option<String>> {
            Ok(match ws.state().get_page(id)? {
                Some(page) => Some(page.title),
                None => ws.state().get_remote(id)?.map(|r| r.title),
            })
        };
        if let Some(id) = file.as_ref().and_then(|f| f.frontmatter.parent_id.clone()) {
            return Ok(ParentRef {
                parent_title: title_of(&id)?,
                parent_id: Some(id),
            });
        }
        let Some((dir, _)) = path.rsplit_once('/') else {
            return Ok(ParentRef {
                parent_id: None,
                parent_title: None,
            });
        };
        let parent_path = format!("{dir}.md");
        if let Some(record) = ws.state().get_page_by_path(&parent_path)? {
            return Ok(ParentRef {
                parent_id: Some(record.page_id),
                parent_title: Some(record.title),
            });
        }
        let new_parent = std::fs::read_to_string(ws.absolute(&parent_path))
            .ok()
            .and_then(|text| crate::frontmatter::parse(&text, &parent_path).ok());
        Ok(ParentRef {
            parent_id: None,
            parent_title: new_parent.map(|f| f.frontmatter.title),
        })
    }

    pub(super) fn note(&self, note: String) {
        if let Ok(mut notes) = self.notes.lock() {
            notes.push(note);
        }
    }

    pub(super) fn take_notes(&self) -> Vec<String> {
        self.notes
            .lock()
            .map(|mut n| std::mem::take(&mut *n))
            .unwrap_or_default()
    }

    pub(super) fn resolve_parent(
        &self,
        ws: &Workspace,
        path: &str,
        file: &MarkdownFile,
        created_ids: &HashMap<String, String>,
    ) -> Result<Option<String>> {
        if let Some(parent) = &file.frontmatter.parent_id {
            return Ok(Some(parent.clone()));
        }
        // A page in `A/B/C.md` is a child of the page in `A/B.md`.
        let Some((dir, _)) = path.rsplit_once('/') else {
            return Ok(None);
        };
        let parent_path = format!("{dir}.md");

        if let Some(id) = created_ids.get(&parent_path) {
            return Ok(Some(id.clone()));
        }
        if let Some(record) = ws.state().get_page_by_path(&parent_path)? {
            return Ok(Some(record.page_id));
        }
        let parent_file = ws.absolute(&parent_path);
        if parent_file.exists() {
            let content = std::fs::read_to_string(&parent_file)
                .map_err(|e| ConfedError::io(format!("reading {parent_path}"), e))?;
            if let Ok(parsed) = crate::frontmatter::parse(&content, &parent_path) {
                return match parsed.frontmatter.page_id() {
                    Some(id) => Ok(Some(id.to_string())),
                    // A parent page that does not exist yet — its create
                    // failed, or was left out of this push. Created without
                    // it, the child would land at the top of the space.
                    None => Err(ConfedError::state_with_hint(
                        format!("{path}: its parent {parent_path} was not created"),
                        "push the parent first; the next push creates this page under it",
                    )),
                };
            }
        }
        Ok(None)
    }

    /// The server stored a body other than the one sent — Cloud re-serializes
    /// what it takes in, a macro's parameters in another order, say. When
    /// the file reads exactly as what was sent, it is rendered again from
    /// what the server has, so file and base agree and the next edit does not
    /// find an untouched block changed. A file that says more is left as it is.
    fn take_in_server_text(
        &self,
        ws: &mut Workspace,
        page_id: &str,
        path: &str,
        sent: &str,
        stored: &str,
    ) -> Result<()> {
        let opts = page_convert_options(ws, path)?;
        let (Ok(as_sent), Ok(as_stored)) = (
            confed_converter::storage_to_markdown(sent, &opts),
            confed_converter::storage_to_markdown(stored, &opts),
        ) else {
            return Ok(());
        };
        let abs = ws.absolute(path);
        let Ok(content) = std::fs::read_to_string(&abs) else {
            return Ok(());
        };
        let mut file = crate::frontmatter::parse(&content, path)?;
        let sent_body = confed_converter::marks::strip(&as_sent.markdown).body;
        if file.body != sent_body || as_sent.markdown == as_stored.markdown {
            return Ok(());
        }
        file.marks.retain(|m| m.id.is_new());
        file.set_body(as_stored.markdown);
        write_atomic(&abs, &file.render()?)?;
        if let Some(mut record) = ws.state().get_page(page_id)? {
            record.markdown_hash = file.content_hash();
            ws.state().upsert_page(&record)?;
        }
        Ok(())
    }

    /// A labels-only change: the labels go up, the page keeps its version,
    /// and the file and base take the labels as the server stores them.
    async fn push_labels_only(
        &self,
        ws: &mut Workspace,
        op: &PushOp,
        page_id: &str,
        file: &MarkdownFile,
        base: &PageRecord,
    ) -> Result<Option<PageChange>> {
        self.sync_labels(page_id, &base.labels, &file.frontmatter.labels)
            .await?;
        let labels = self
            .client
            .get_labels(&PageId::new(page_id))
            .await
            .unwrap_or_else(|_| file.frontmatter.labels.clone());
        let mut written = file.clone();
        written.frontmatter.labels = labels.clone();
        write_atomic(&ws.absolute(&op.path), &written.render()?)?;
        let mut record = base.clone();
        record.labels = labels.clone();
        record.markdown_hash = written.content_hash();
        ws.state().upsert_page(&record)?;
        if let Some(mut remote) = ws.state().get_remote(page_id)? {
            remote.labels = labels;
            ws.state().upsert_remote(&remote)?;
        }
        ws.state().log(
            "push-update",
            Some(page_id),
            Some(base.version),
            Some(base.version),
            "ok",
            Some("labels"),
        )?;
        Ok(Some(PageChange {
            page_id: page_id.to_string(),
            path: op.path.clone(),
            title: base.title.clone(),
            from_version: Some(base.version),
            to_version: Some(base.version),
            ops: op.ops.clone(),
            parent: None,
        }))
    }

    pub(super) async fn sync_labels(
        &self,
        page_id: &str,
        base: &[String],
        desired: &[String],
    ) -> Result<()> {
        let id = PageId::new(page_id);
        for label in desired.iter().filter(|l| !base.contains(l)) {
            self.client.add_label(&id, label).await?;
        }
        for label in base.iter().filter(|l| !desired.contains(l)) {
            self.client.remove_label(&id, label).await?;
        }
        Ok(())
    }

    /// The page a push created without learning so — its answer lost, or
    /// confed stopped before writing the id down — when `journal` says one
    /// was sent. Found by title where the push put it, and taken only when
    /// it is that page ([`is_the_lost_create`]): a page somebody else made
    /// with the same title is left alone, and the create is sent.
    pub(super) async fn find_lost_create(
        &self,
        ws: &Workspace,
        journal: &str,
        parent_id: Option<&str>,
    ) -> Result<Option<(Page, SentCreate)>> {
        let Some(record) = ws.state().get_meta(journal)? else {
            return Ok(None);
        };
        let Ok(sent) = serde_json::from_str::<SentCreate>(&record) else {
            ws.state().delete_meta(journal)?;
            return Ok(None);
        };
        let found = match self
            .client
            .find_page_by_title(&self.space.key, &sent.title)
            .await
        {
            Ok(found) => found,
            // Nowhere to look: creating is all that is left, as before.
            Err(confed_api::ApiError::Unsupported { .. }) => None,
            Err(e) => return Err(e.into()),
        };
        let parent = parent_id.or(sent.parent_id.as_deref());
        let Some(summary) =
            found.filter(|p| p.parent_id.as_ref().map(|id| id.0.as_str()) == parent)
        else {
            ws.state().delete_meta(journal)?;
            return Ok(None);
        };
        let page = self
            .client
            .get_page(&summary.id, BodyFormat::Storage)
            .await?;
        let me = self.client.whoami().await.ok().map(|u| u.display_name);
        if !is_the_lost_create(&page, &sent, me.as_deref()) {
            tracing::info!(
                target: "confed::sync",
                page = %summary.id, title = %summary.title,
                "a page with this title is there, but not the one the earlier push sent"
            );
            ws.state().delete_meta(journal)?;
            return Ok(None);
        }
        tracing::info!(
            target: "confed::sync",
            page = %summary.id, title = %summary.title,
            "an earlier push created this page without recording it; taking it up"
        );
        Ok(Some((page, sent)))
    }

    /// After a successful upload, advance the base and rewrite managed frontmatter.
    ///
    /// `server_labels` is for an update whose labels could not all be changed:
    /// the labels the page has on the server, which the base records instead
    /// of the file's, so the difference is still there for the next push.
    pub(super) fn commit_page(
        &self,
        ws: &mut Workspace,
        page: &Page,
        path: &str,
        local: &MarkdownFile,
        server_labels: Option<&[String]>,
    ) -> Result<()> {
        let summary = &page.summary;
        let convert_opts = page_convert_options(ws, path)?;

        let mut file = local.clone();
        file.frontmatter.managed = Some(Managed {
            schema: crate::frontmatter::SCHEMA_VERSION,
            page_id: summary.id.0.clone(),
            // The server's answer names the space, when it does; else this
            // workspace's. Not the larger of the two strings.
            space_key: if summary.space_key.is_empty() {
                ws.space_key().unwrap_or_default()
            } else {
                summary.space_key.clone()
            },
            version: summary.version,
            status: summary.status.as_str().to_string(),
            position: summary.position,
            created: summary.created_at.clone(),
            updated: summary.updated_at.clone(),
            author: summary.author.clone(),
            attachments: attachments::to_refs(&ws.state().page_attachments(&summary.id.0)?),
        });
        file.frontmatter.title = summary.title.clone();

        // The id goes into the file first. Everything after it can fail and
        // be redone; a page the file does not name would be created again.
        //
        // The file is read again first: one saved while the request was out
        // is a newer edit, not what was sent. It keeps its text and gets only
        // the managed block, and the base stays what was sent, so the page
        // reads as modified and the edit goes up with the next push.
        let on_disk = std::fs::read_to_string(ws.absolute(path))
            .ok()
            .and_then(|text| crate::frontmatter::parse(&text, path).ok())
            .filter(|now| !now.matches_hash(&local.content_hash()));
        match on_disk {
            Some(mut newer) => {
                newer.frontmatter.managed = file.frontmatter.managed.clone();
                write_atomic(&ws.absolute(path), &newer.render()?)?;
            }
            None => write_atomic(&ws.absolute(path), &file.render()?)?,
        }
        let mut recorded = file;
        if let Some(labels) = server_labels {
            recorded.frontmatter.labels = labels.to_vec();
        }
        // The server's response is the new truth, including for the copy on disk.
        self.write_storage_copy(ws, path, &page.body_storage)?;

        // Only the block map comes of this; without one, the next push of the
        // page regenerates its body rather than patching it.
        let block_map =
            match confed_converter::storage_to_markdown(&page.body_storage, &convert_opts) {
                Ok(converted) => serde_json::to_string(&converted.block_map).ok(),
                Err(e) => {
                    tracing::warn!(
                        target: "confed::sync",
                        page = %summary.id, error = %e,
                        "could not read back the body the server stored"
                    );
                    None
                }
            };

        let slug = path
            .rsplit('/')
            .next()
            .and_then(|f| f.strip_suffix(".md"))
            .unwrap_or(path)
            .to_string();

        // The base and the remote copy advance together.
        ws.state().atomically(|state| {
            state.upsert_page(&PageRecord {
                page_id: summary.id.0.clone(),
                title: summary.title.clone(),
                slug,
                local_path: path.to_string(),
                parent_id: summary.parent_id.as_ref().map(|p| p.0.clone()),
                position: summary.position,
                version: summary.version,
                status: summary.status.as_str().to_string(),
                labels: recorded.frontmatter.labels.clone(),
                author: summary.author.clone(),
                created_at: summary.created_at.clone(),
                updated_at: summary.updated_at.clone(),
                storage_body: page.body_storage.clone(),
                storage_hash: hash_str(&page.body_storage),
                markdown_hash: recorded.content_hash(),
                block_map,
                sync_state: SyncState::Clean,
                synced_at: now(),
                render_key: render_key(&page.body_storage, &convert_opts.users),
            })?;

            state.upsert_remote(&RemotePage {
                page_id: summary.id.0.clone(),
                title: summary.title.clone(),
                parent_id: summary.parent_id.as_ref().map(|p| p.0.clone()),
                position: summary.position,
                version: summary.version,
                status: summary.status.as_str().to_string(),
                labels: recorded.frontmatter.labels.clone(),
                author: summary.author.clone(),
                created_at: summary.created_at.clone(),
                updated_at: summary.updated_at.clone(),
                storage_body: Some(page.body_storage.clone()),
                storage_hash: Some(hash_str(&page.body_storage)),
                fetched_at: now(),
                deleted: false,
            })
        })
    }
}

#[cfg(test)]
mod lost_create_tests {
    use super::*;
    use confed_api::{PageStatus, PageSummary};

    fn page(body: &str, version: u32, author: &str, created: &str) -> Page {
        Page {
            summary: PageSummary {
                id: PageId::new("1001"),
                title: "Onboarding".into(),
                space_key: "DOCS".into(),
                parent_id: None,
                position: None,
                version,
                status: PageStatus::Current,
                labels: Some(Vec::new()),
                author: Some(author.into()),
                created_at: Some(created.into()),
                updated_at: Some(created.into()),
                container_parent: None,
                container_id: None,
            },
            body_storage: body.into(),
        }
    }

    fn sent(body: &str, at: &str) -> SentCreate {
        SentCreate {
            title: "Onboarding".into(),
            parent_id: None,
            content_hash: String::new(),
            storage_hash: Some(hash_str(&confed_converter::pretty::minify(body))),
            sent_at: Some(at.into()),
        }
    }

    #[test]
    fn the_body_it_was_sent_with_identifies_it() {
        let sent = sent("<p>Фраза 1.</p>", "2026-11-10T10:00:00Z");
        assert!(is_the_lost_create(
            &page("<p>Фраза 1.</p>", 4, "Bob Lee", "2020-01-01T00:00:00Z"),
            &sent,
            Some("Alice Ng")
        ));
    }

    /// A server that rewrites the body on save: a first version by this user,
    /// made no earlier than the request, is the one.
    #[test]
    fn otherwise_a_fresh_untouched_page_of_ones_own_is_it() {
        let sent = sent("<p>Фраза 1.</p>", "2026-11-10T10:00:00Z");
        let rewritten = "<p local-id=\"x\">Фраза 1.</p>";
        let me = Some("Alice Ng");
        assert!(is_the_lost_create(
            &page(rewritten, 1, "Alice Ng", "2026-11-10T10:00:02Z"),
            &sent,
            me
        ));
        assert!(
            is_the_lost_create(
                &page(rewritten, 1, "Alice Ng", "2026-11-10T09:55:00Z"),
                &sent,
                me
            ),
            "within the clock skew"
        );
        assert!(
            !is_the_lost_create(
                &page(rewritten, 2, "Alice Ng", "2026-11-10T10:00:02Z"),
                &sent,
                me
            ),
            "edited since"
        );
        assert!(
            !is_the_lost_create(
                &page(rewritten, 1, "Bob Lee", "2026-11-10T10:00:02Z"),
                &sent,
                me
            ),
            "someone else's"
        );
        assert!(
            !is_the_lost_create(
                &page(rewritten, 1, "Alice Ng", "2026-11-09T10:00:00Z"),
                &sent,
                me
            ),
            "there before"
        );
        assert!(
            !is_the_lost_create(
                &page(rewritten, 1, "Alice Ng", "2026-11-10T10:00:02Z"),
                &sent,
                None
            ),
            "who am I unknown"
        );
    }
}
