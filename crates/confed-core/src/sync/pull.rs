//! Bringing working files in line with what fetch saw: decide, place, write,
//! merge, and keep each page's sidecar in step.

use super::{
    attachments, comment_convert_options, comments, hash_str, inline_marks_for, listed_attachments,
    marks, merge, missing_comment_attachments, needs_download, no_page_matches, now,
    page_convert_options, path_matches, paths, pending_comment_work, prune_empty_dirs, render_key,
    same_refs, sidecar_is_current, storage_file_text, sync_marks, unmatched_scope, worktree,
    would_download, write_atomic, write_attachment_refs, AttachmentSync, BlockMap, CommentRecord,
    ConfedError, ConvertContext, Extra, ExtrasRead, FetchOptions, FetchWork, Frontmatter, HashMap,
    LocalFile, Managed, MarkdownFile, PageId, PageRecord, PageState, PageStatus, Path, Placement,
    RemoteLabel, RemotePage, Rendering, Result, ScalarMerge, Serialize, SyncEngine, SyncState,
    Workspace,
};
use crate::error::with_causes;

/// What a pull should do.
#[derive(Clone, Debug, Default)]
#[expect(clippy::struct_excessive_bools, reason = "each is one flag of `pull`")]
pub struct PullOptions {
    /// Path globs / page ids limiting what is materialized.
    pub scope: Vec<String>,
    /// Work from the last fetch, without asking the server.
    pub no_fetch: bool,
    /// Overwrite local changes instead of stopping.
    pub force: bool,
    /// Make every tracked page match the server again, discarding local edits,
    /// merges, conflicts and comment drafts, and re-downloading attachments.
    ///
    /// Modelled on `git reset --hard`: it discards local changes to pages confed
    /// tracks, and leaves files that exist only locally alone. Implies `force`.
    pub reset: bool,
    /// Refuse to merge; treat every diverged page as a clobber.
    pub no_merge: bool,
    /// Report what would change, and change nothing.
    pub dry_run: bool,
    /// Download attachments too.
    pub with_attachments: bool,
    /// Update comments too.
    pub with_comments: bool,
    /// See [`FetchOptions::allow_mass_delete`].
    pub allow_mass_delete: bool,
    /// Pages whose local work the pull would overwrite are left alone and
    /// listed in `skipped_dirty`, and the pull still succeeds — the caller
    /// says what that means. Without it, such a pull fails (exit 7) after
    /// pulling everything else, naming them.
    pub report_blocked: bool,
}

impl PullOptions {
    /// Pull attachments and comments along with the pages.
    #[must_use]
    pub fn everything() -> Self {
        Self {
            with_attachments: true,
            with_comments: true,
            ..Default::default()
        }
    }
}

/// What a pull did, or in a dry run would do.
#[derive(Clone, Debug, Default, Serialize)]
pub struct PullOutcome {
    /// Stopped by Ctrl-C: what is listed was done, and the rest is left for
    /// the next run. Only in the JSON when true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    /// The pages that got a file.
    pub created: Vec<PageChange>,
    /// The pages whose file was replaced by the server's version.
    pub updated: Vec<PageChange>,
    /// The pages where both sides' changes were merged.
    pub merged: Vec<PageChange>,
    /// The pages left with conflicts to resolve.
    pub conflicted: Vec<PageChange>,
    /// The pages whose file was removed.
    pub deleted: Vec<PageChange>,
    /// The pages whose file moved.
    pub moved: Vec<MovedPage>,
    /// Pages left untouched because writing would have destroyed local work.
    pub skipped_dirty: Vec<BlockedPage>,
    /// Pages whose local changes `--reset` or `--force` deliberately discarded.
    pub discarded: Vec<PageChange>,
    /// How many attachments were downloaded.
    pub attachments_downloaded: usize,
    /// Local copies removed because the server no longer has the attachment.
    pub attachments_removed: usize,
    /// Whether this is only what would be done.
    pub dry_run: bool,
    /// Files confed had no record of — a fresh clone of a workspace, a
    /// deleted `.state.db` — taken back on the version they name, so their
    /// edits are local changes like any other. By path.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub adopted: Vec<String>,
    /// What the user should know besides the changes: comments that could not
    /// be re-read, say. Reported as warnings, not as part of the result.
    #[serde(skip)]
    pub warnings: Vec<String>,
}

impl PullOutcome {
    /// Whether nothing changed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.created.is_empty()
            && self.updated.is_empty()
            && self.merged.is_empty()
            && self.conflicted.is_empty()
            && self.deleted.is_empty()
            && self.moved.is_empty()
    }
}

/// A page that changed, and its versions before and after.
#[derive(Clone, Debug, Serialize)]
pub struct PageChange {
    /// The page's id.
    pub page_id: String,
    /// The file, relative to the workspace.
    pub path: String,
    /// The page's title.
    pub title: String,
    /// The version before, or `None` for a new page.
    pub from_version: Option<u32>,
    /// The version after, or `None` when there is none yet.
    pub to_version: Option<u32>,
    /// Which aspects changed: any of `body`, `title`, `labels`, `parent`,
    /// `delete`. Empty for pull-side changes, which always rewrite the file —
    /// except `attachments` and `comments`, for a pull that found only those
    /// changed (the page's text and its version are as they were).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ops: Vec<String>,
    /// For a page a `push --dry-run` would create: where. `None` elsewhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<ParentRef>,
}

/// The parent a new page would be created under.
#[derive(Clone, Debug, Serialize)]
pub struct ParentRef {
    /// `None` for the top of the space.
    pub parent_id: Option<String>,
    /// The title of that page, when known.
    pub parent_title: Option<String>,
}

/// A page whose file moved.
#[derive(Clone, Debug, Serialize)]
pub struct MovedPage {
    /// The page's id.
    pub page_id: String,
    /// The path it had.
    pub from: String,
    /// The path it has now.
    pub to: String,
}

/// A page that was left alone, and why.
#[derive(Clone, Debug, Serialize)]
pub struct BlockedPage {
    /// The page's id.
    pub page_id: String,
    /// The file, relative to the workspace.
    pub path: String,
    /// Why, for a person.
    pub reason: String,
    /// Why, for code: what decides the exit code and what to suggest. Not in
    /// the JSON, whose `reason` is the documented field.
    #[serde(skip)]
    pub kind: Blocked,
}

/// What stops a page from going up or coming down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Blocked {
    /// The file still has merge conflict markers.
    Conflicted,
    /// The server has a newer version than the file was based on.
    Stale,
    /// Local work that the operation would overwrite or drop.
    LocalWork,
    /// Something only `--allow-delete` may do.
    NeedsAllowDelete,
    /// Its parent is in another space: `confed instance mv`'s work.
    CrossSpace,
    /// Anything else.
    #[default]
    Other,
}

impl Blocked {
    /// Whether this is a version conflict: what `pull` and then `push` fix,
    /// and what exit 4 means.
    #[must_use]
    pub fn is_conflict(self) -> bool {
        matches!(self, Blocked::Conflicted | Blocked::Stale)
    }
}

/// What to say about comment work whose page is gone from the server.
pub(super) fn deleted_page_message(path: &str) -> String {
    format!(
        "{path}: the page no longer exists on the server (deleted?), so its comment drafts \
         cannot be posted; they are kept — copy what you need, then `confed pull --force` \
         removes the page and its drafts"
    )
}

/// What a pull reads once and every pass of it consults: the server's
/// pages, the base, each page's status and placement, and how to render.
pub(super) struct PullView<'a> {
    pub(super) remote: &'a [RemotePage],
    pub(super) base: &'a [PageRecord],
    pub(super) placements: &'a HashMap<String, Placement>,
    pub(super) render: &'a Rendering,
    pub(super) files_by_id: HashMap<&'a str, &'a LocalFile>,
    pub(super) base_by_id: HashMap<&'a str, &'a PageRecord>,
    /// The statuses by page id: looked up once per page, so not by a scan.
    pub(super) status_by_id: HashMap<&'a str, &'a PageStatus>,
    pub(super) claimed: Vec<&'a str>,
    pub(super) claimed_sidecars: Vec<&'a str>,
    /// Whether attachments and comments are read for every page in scope,
    /// not only for those the checks point at.
    pub(super) insist: bool,
}

/// What `pull` should do with one page.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum PullAction {
    Nothing,
    Create,
    /// Base is behind and there is nothing local to lose.
    Overwrite,
    Merge,
    Delete,
    /// Writing would destroy local work.
    Blocked(String),
}

/// A page's comments, their bodies rendered with the page's own context —
/// the people this workspace knows, the pages it can link to — as the body
/// is, and stored so. A fetch stores a body rendered with none, which shows a
/// mention or a page link as a raw `confluence` block.
fn render_comment_bodies(
    ws: &Workspace,
    page_id: &str,
    page_path: &str,
) -> Result<Vec<CommentRecord>> {
    let mut records = ws.state().page_comments(page_id)?;
    let Ok(opts) = comment_convert_options(ws, page_path) else {
        return Ok(records);
    };
    for record in &mut records {
        let named = super::fetch::author_name(ws, record.author.clone());
        if named != record.author {
            record.author = named;
            ws.state().upsert_comment(record)?;
        }
        let Some(storage) = record.body_storage.as_deref() else {
            continue;
        };
        let Ok(converted) = confed_converter::storage_to_markdown(storage, &opts) else {
            continue;
        };
        if converted.markdown != record.body_markdown {
            record.body_markdown = converted.markdown;
            ws.state().upsert_comment(record)?;
        }
    }
    Ok(records)
}

/// A pull that left pages alone to keep their local work: each named, with
/// why, and the ways out.
#[must_use]
pub fn blocked_error(blocked: &[BlockedPage]) -> ConfedError {
    let named: Vec<String> = blocked
        .iter()
        .map(|b| format!("{} ({}): {}", b.path, b.page_id, b.reason))
        .collect();
    ConfedError::state_with_hint(
        format!(
            "{} page(s) have local changes that `pull` would overwrite, so they were left as \
             they are (everything else was pulled): {}",
            blocked.len(),
            named.join("; ")
        ),
        blocked_hint(blocked),
    )
}

/// What to do about pages a pull left alone.
#[must_use]
pub fn blocked_hint(blocked: &[BlockedPage]) -> String {
    if blocked.iter().any(|b| b.reason.contains("on the server")) {
        "a page removed on the server has nothing to push to: `confed pull --force <path>` drops \
         your copy, or keep the text as a new page — `confed rm --keep-local <path>`, take \
         `page_id` out of the file, and push; for the others, `confed diff` and push first, or \
         `confed pull --force <path>`"
            .to_string()
    } else {
        "review with `confed diff`, then push your changes first, or re-run with --force \
         (or `confed pull --force <path>`) to discard local edits"
            .to_string()
    }
}

/// `scope` with the id of every tracked page whose file a pattern matches
/// where it is now, though the page is placed elsewhere; `None` when that adds
/// nothing.
fn by_current_paths(
    scope: &[String],
    base: &[PageRecord],
    placements: &HashMap<String, Placement>,
) -> Option<Vec<String>> {
    let mut out = scope.to_vec();
    for record in base {
        let moving = placements
            .get(&record.page_id)
            .is_some_and(|p| p.path != record.local_path);
        if moving
            && !out.contains(&record.page_id)
            && scope
                .iter()
                .any(|pattern| path_matches(pattern, &record.local_path))
        {
            out.push(record.page_id.clone());
        }
    }
    (out.len() > scope.len()).then_some(out)
}

pub(super) fn decide_pull(
    remote: &RemotePage,
    status: Option<&PageStatus>,
    base: Option<&PageRecord>,
    opts: &PullOptions,
    stale_rendering: bool,
) -> PullAction {
    if remote.deleted {
        if base.is_none() && status.is_none() {
            return PullAction::Nothing;
        }
        return match status.map(|s| s.local_dirty) {
            Some(true) if !opts.force => PullAction::Blocked(
                "removed on the server (deleted, trashed, archived or moved to another space), \
                 or out of this workspace's --root/--label scope now, but modified locally"
                    .to_string(),
            ),
            _ => PullAction::Delete,
        };
    }
    let Some(status) = status else {
        return if base.is_none() {
            PullAction::Create
        } else {
            PullAction::Overwrite
        };
    };

    // Re-rendered only when there is nothing local to lose (ADR-0013#d216)
    if stale_rendering && status.state == PageState::Unchanged && remote.storage_body.is_some() {
        return PullAction::Overwrite;
    }

    // A server move need not raise the version (SPEC-0001#s61)
    if matches!(status.state, PageState::Unchanged | PageState::Modified) {
        if let Some(base) = base {
            let placed_elsewhere = remote.parent_id != base.parent_id
                || remote.title != base.title
                || remote.position != base.position;
            if placed_elsewhere && remote.storage_body.is_some() {
                return match status.state {
                    PageState::Unchanged => PullAction::Overwrite,
                    _ if opts.reset => PullAction::Overwrite,
                    _ if opts.no_merge => PullAction::Blocked(
                        "moved or renamed on the server, and modified locally (merging disabled)"
                            .into(),
                    ),
                    _ => PullAction::Merge,
                };
            }
        }
    }

    if opts.reset && remote.storage_body.is_some() {
        return PullAction::Overwrite;
    }

    match status.state {
        PageState::RemoteNew => PullAction::Create,
        // Without a base record, local work cannot be told apart, so refuse (ADR-0013#d217)
        PageState::Untracked => {
            if opts.force || opts.reset {
                PullAction::Overwrite
            } else {
                PullAction::Blocked(
                    "this file names a page confed has no record of, so its contents cannot be \
                     compared with the server"
                        .into(),
                )
            }
        }
        PageState::Behind => PullAction::Overwrite,
        // Merging over conflict markers would let push upload them (ADR-0013#d218)
        PageState::Conflicted if !(opts.force || opts.reset) => PullAction::Nothing,
        PageState::Diverged | PageState::Conflicted => {
            if opts.force || opts.reset {
                PullAction::Overwrite
            } else if opts.no_merge {
                PullAction::Blocked("local edits and remote edits (merging disabled)".into())
            } else {
                PullAction::Merge
            }
        }
        PageState::LocalDeleted => {
            if opts.force || opts.reset {
                PullAction::Create
            } else {
                PullAction::Nothing
            }
        }
        _ => PullAction::Nothing,
    }
}

pub(super) fn link_map(placements: &HashMap<String, Placement>) -> HashMap<String, String> {
    placements
        .iter()
        .map(|(id, p)| (id.clone(), p.path.clone()))
        .collect()
}

/// Move a page's sidecar to follow a rename.
///
/// The destination may already exist, because pull writes the new page's
/// comment sidecar before it gets here; anything not already at the destination
/// is carried over, then the old directory is removed.
pub(super) fn move_sidecar(old: &Path, new: &Path) {
    if !old.is_dir() || old == new {
        return;
    }
    if !new.exists() && std::fs::rename(old, new).is_ok() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(old) else {
        return;
    };
    let _ = std::fs::create_dir_all(new);
    for entry in entries.filter_map(std::result::Result::ok) {
        let destination = new.join(entry.file_name());
        if destination.exists() {
            // Pull makes the new copy, so the old one is redundant (ADR-0013#d219)
            let _ = std::fs::remove_file(entry.path());
        } else {
            let _ = std::fs::rename(entry.path(), &destination);
        }
    }
    let _ = std::fs::remove_dir(old);
}

impl SyncEngine {
    /// Materialize the fetched state into working files.
    ///
    /// # Errors
    ///
    /// Returns an error when the server cannot be reached, or the workspace cannot be
    /// written. A page that cannot be merged is in the outcome instead.
    #[expect(
        clippy::too_many_lines,
        reason = "one step after another, sharing the plan"
    )]
    pub async fn pull(&self, ws: &mut Workspace, opts: &PullOptions) -> Result<PullOutcome> {
        let (warnings, read, interrupted) = self.fetch_before_pull(ws, opts).await?;
        let mut outcome = PullOutcome {
            dry_run: opts.dry_run,
            warnings,
            interrupted,
            ..Default::default()
        };
        if interrupted {
            return Ok(outcome);
        }

        let (files, _) = worktree::read_working_files(ws)?;
        Self::reconcile_paths(ws, &files)?;
        if !(opts.dry_run || opts.force || opts.reset) {
            outcome.adopted = self.adopt_untracked(ws, &files).await?;
        }
        let base = ws.state().all_pages()?;
        let mut remote = ws.state().all_remote()?;
        let placements = Self::plan_placements(&remote, &base);
        let followed;
        let opts = match by_current_paths(&opts.scope, &base, &placements) {
            Some(scope) => {
                followed = PullOptions {
                    scope,
                    ..opts.clone()
                };
                &followed
            }
            None => opts,
        };
        // Labels change without a new version (SPEC-0001#s62)
        if (!opts.scope.is_empty() || opts.force || opts.reset) && !opts.no_fetch {
            let ids: Vec<String> = remote
                .iter()
                .filter(|r| !r.deleted && r.storage_body.is_some())
                .filter(|r| Self::in_scope(&opts.scope, &placements, &r.page_id))
                .map(|r| r.page_id.clone())
                .collect();
            outcome
                .warnings
                .extend(self.refresh_labels(ws, &ids).await?);
            remote = ws.state().all_remote()?;
        }
        let statuses = worktree::compute_status(&files, &base, &remote);
        let paths: Vec<String> = opts
            .scope
            .iter()
            .filter(|s| !s.chars().all(|c| c.is_ascii_digit()))
            .cloned()
            .collect();
        let unmatched = unmatched_scope(
            &paths,
            &placements
                .iter()
                .map(|(id, p)| (id.as_str(), p.path.as_str()))
                .chain(
                    base.iter()
                        .map(|b| (b.page_id.as_str(), b.local_path.as_str())),
                )
                .chain(remote.iter().map(|r| (r.page_id.as_str(), ""))),
        );
        if !unmatched.is_empty() {
            return Err(no_page_matches(&unmatched));
        }
        let render = Rendering {
            links: link_map(&placements),
            ctx: ConvertContext::load(ws)?,
        };
        let view = PullView {
            remote: &remote,
            base: &base,
            placements: &placements,
            render: &render,
            files_by_id: files
                .iter()
                .filter_map(|f| f.file.frontmatter.page_id().map(|id| (id, f)))
                .collect(),
            base_by_id: base.iter().map(|p| (p.page_id.as_str(), p)).collect(),
            status_by_id: statuses
                .iter()
                .rev()
                .filter_map(|s| Some((s.page_id.as_deref()?, s)))
                .collect(),
            // A path another page is taking over is never removed (ADR-0013#d220)
            claimed: placements.values().map(|p| p.path.as_str()).collect(),
            claimed_sidecars: placements.values().map(|p| p.sidecar.as_str()).collect(),
            insist: !opts.scope.is_empty() || opts.force || opts.reset,
        };

        // One blocked page must not hold up the space (ADR-0013#d221)
        let plan = Self::plan_pull(ws, opts, &view, &mut outcome)?;

        if view.insist {
            self.reread_extras(ws, opts, &view, &read, &mut outcome)
                .await?;
            if outcome.interrupted {
                self.progress.finish();
                return Ok(outcome);
            }
        }

        self.progress.stage(
            if opts.dry_run { "Checking" } else { "Writing" },
            Some(plan.len()),
        );
        let mut handled: Vec<String> = Vec::new();
        for (remote_page, action) in plan {
            if self.interrupt.requested() {
                outcome.interrupted = true;
                break;
            }
            handled.push(remote_page.page_id.clone());
            self.pull_one(ws, opts, &view, remote_page, action, &mut outcome)
                .await?;
        }

        if !outcome.interrupted {
            self.tend_unpulled_sidecars(ws, opts, &view, &handled, &mut outcome)
                .await?;
        }
        if !outcome.interrupted {
            Self::warn_missing_comment_attachments(ws, opts, &view, &mut outcome)?;
        }
        if !opts.reset {
            for status in view
                .status_by_id
                .values()
                .filter(|s| s.state == PageState::Conflicted)
            {
                let Some(page_id) = status.page_id.as_deref() else {
                    continue;
                };
                let listed = outcome.conflicted.iter().any(|c| c.page_id == page_id)
                    || outcome
                        .merged
                        .iter()
                        .chain(&outcome.updated)
                        .any(|c| c.page_id == page_id);
                if listed || !Self::in_scope(&opts.scope, view.placements, page_id) {
                    continue;
                }
                let still = ws
                    .state()
                    .get_page(page_id)?
                    .is_some_and(|b| b.sync_state == SyncState::Conflicted);
                if still {
                    outcome.conflicted.push(PageChange {
                        page_id: page_id.to_string(),
                        path: status.path.clone(),
                        title: status.title.clone(),
                        from_version: status.base_version,
                        to_version: status.base_version,
                        ops: vec!["unresolved".to_string()],
                        parent: None,
                    });
                }
            }
            outcome.conflicted.sort_by(|a, b| a.path.cmp(&b.path));
        }
        outcome.warnings.extend(self.take_notes());

        self.progress.finish();
        if !outcome.skipped_dirty.is_empty() && !opts.force && !opts.reset && !opts.report_blocked {
            return Err(blocked_error(&outcome.skipped_dirty));
        }
        Ok(outcome)
    }

    /// Fetch first, unless told not to: what it could not read becomes the
    /// pull's first warnings, and what it did read is not asked for twice.
    async fn fetch_before_pull(
        &self,
        ws: &mut Workspace,
        opts: &PullOptions,
    ) -> Result<(Vec<String>, ExtrasRead, bool)> {
        let mut warnings: Vec<String> = Vec::new();
        let mut read = ExtrasRead::default();
        let mut interrupted = false;
        if !opts.no_fetch {
            let fetch_opts = FetchOptions {
                allow_mass_delete: opts.allow_mass_delete,
                ..Default::default()
            };
            let (fetch, fetched) = self.fetch_tracking(ws, &fetch_opts).await?;
            read = fetched;
            interrupted = fetch.interrupted;
            warnings.extend(fetch.failed.iter().map(|f| {
                let name = if f.title.is_empty() {
                    &f.page_id
                } else {
                    &f.title
                };
                format!("{name} ({}): {}", f.page_id, f.error)
            }));
            warnings.extend(fetch.check_warnings());
        }
        Ok((warnings, read, interrupted))
    }

    /// Pass one: what to do with each page in scope. A page whose local work
    /// the plan would overwrite is listed in `skipped_dirty`.
    fn plan_pull(
        ws: &Workspace,
        opts: &PullOptions,
        view: &PullView<'_>,
        outcome: &mut PullOutcome,
    ) -> Result<Vec<(RemotePage, PullAction)>> {
        let known_users = &view.render.ctx.users;
        // Old text must never be stamped with a new version (ADR-0013#d222)
        let owed: Vec<String> = ws
            .state()
            .pending_fetches()?
            .into_iter()
            .filter(|(_, needs)| needs.iter().any(|n| n == "body"))
            .map(|(id, _)| id)
            .collect();
        let mut plan: Vec<(RemotePage, PullAction)> = Vec::new();
        for remote_page in view.remote {
            if !Self::in_scope(&opts.scope, view.placements, &remote_page.page_id) {
                continue;
            }
            if owed.contains(&remote_page.page_id) && !remote_page.deleted {
                if opts.no_fetch {
                    outcome.warnings.push(format!(
                        "{} ({}): its content has not been fetched yet, so it is left as it \
                         is; `confed pull` fetches it",
                        remote_page.title, remote_page.page_id
                    ));
                }
                continue;
            }
            let status = view.status_by_id.get(remote_page.page_id.as_str()).copied();
            let base_record = view.base_by_id.get(remote_page.page_id.as_str()).copied();
            let stale_rendering = match (base_record, &remote_page.storage_body) {
                (Some(base), Some(body)) => base.render_key != render_key(body, known_users),
                _ => false,
            };
            let mut action = decide_pull(remote_page, status, base_record, opts, stale_rendering);
            if action == PullAction::Nothing
                && remote_page.storage_body.is_some()
                && status.is_some_and(|s| s.state == PageState::Unchanged)
            {
                let placed = view
                    .placements
                    .get(&remote_page.page_id)
                    .map(|p| p.path.as_str());
                if base_record.is_some_and(|b| placed.is_some_and(|p| p != b.local_path)) {
                    action = PullAction::Overwrite;
                }
            }
            if let Some(status) = status.filter(|s| {
                s.state == PageState::Conflicted && s.remote_ahead && action == PullAction::Nothing
            }) {
                outcome.warnings.push(format!(
                    "{}: changed on the server again, but its last merge conflict is not resolved; \
                     run `confed resolve`, push, then pull",
                    status.path
                ));
            }
            // Unsent comments are local work too (ADR-0013#d223)
            if action == PullAction::Delete && !opts.force && !opts.reset {
                let pending = base_record.map_or(0, |b| pending_comment_work(ws, &b.local_path));
                if pending > 0 {
                    action = PullAction::Blocked(format!(
                        "deleted on the server, with {pending} unsent comment draft(s) that can \
                         no longer be posted; copy what you need, then `confed pull --force` \
                         removes the page and its drafts"
                    ));
                }
            }
            if let PullAction::Blocked(reason) = &action {
                outcome.skipped_dirty.push(BlockedPage {
                    page_id: remote_page.page_id.clone(),
                    path: status.map(|s| s.path.clone()).unwrap_or_default(),
                    reason: reason.clone(),
                    kind: Blocked::LocalWork,
                });
            }
            if !matches!(action, PullAction::Nothing) {
                plan.push((remote_page.clone(), action));
            }
        }

        Ok(plan)
    }

    /// The check fetch makes finds what was added or edited, through a
    /// search; this is the request that cannot miss, and the one that sees a
    /// deletion: the attachments and comments of every page in scope, read
    /// again unless this run already has.
    async fn reread_extras(
        &self,
        ws: &mut Workspace,
        opts: &PullOptions,
        view: &PullView<'_>,
        read: &ExtrasRead,
        outcome: &mut PullOutcome,
    ) -> Result<()> {
        if !opts.no_fetch {
            let work: Vec<FetchWork> = view
                .remote
                .iter()
                .filter(|r| !r.deleted && r.storage_body.is_some())
                .filter(|r| Self::in_scope(&opts.scope, view.placements, &r.page_id))
                .map(|r| FetchWork {
                    page_id: r.page_id.clone(),
                    body: false,
                    attachments: opts.with_attachments && !read.attachments.contains(&r.page_id),
                    comments: opts.with_comments && !read.comments.contains(&r.page_id),
                })
                .filter(|w| w.attachments || w.comments)
                .collect();
            let titles: HashMap<String, String> = view
                .remote
                .iter()
                .map(|r| (r.page_id.clone(), r.title.clone()))
                .collect();
            self.progress
                .stage("Reading attachments and comments", Some(work.len()));
            let tally = self.run_fetches(ws, work, &titles).await?;
            outcome.interrupted = tally.interrupted;
            outcome.warnings.extend(tally.failed.iter().map(|f| {
                let path = view
                    .placements
                    .get(&f.page_id)
                    .map_or(f.page_id.as_str(), |p| &p.path);
                format!("{path}: {}", f.error)
            }));
        }
        Ok(())
    }

    /// Pass two, for one page: delete it, or write or merge it at its
    /// placement — following a server-side rename, and bringing its sidecar
    /// along — and then its attachments and comments.
    #[expect(clippy::too_many_lines, reason = "one arm per action")]
    async fn pull_one(
        &self,
        ws: &mut Workspace,
        opts: &PullOptions,
        view: &PullView<'_>,
        remote_page: RemotePage,
        action: PullAction,
        outcome: &mut PullOutcome,
    ) -> Result<()> {
        let local = view.files_by_id.get(remote_page.page_id.as_str()).copied();
        let base_record = view.base_by_id.get(remote_page.page_id.as_str()).copied();

        if action == PullAction::Delete {
            let path = base_record
                .map(|b| b.local_path.clone())
                .unwrap_or_default();
            let dirty = view
                .status_by_id
                .get(remote_page.page_id.as_str())
                .is_some_and(|s| s.local_dirty);
            if (opts.force || opts.reset) && (dirty || pending_comment_work(ws, &path) > 0) {
                outcome.discarded.push(PageChange {
                    page_id: remote_page.page_id.clone(),
                    path: path.clone(),
                    title: remote_page.title.clone(),
                    from_version: base_record.map(|b| b.version),
                    to_version: None,
                    ops: Vec::new(),
                    parent: None,
                });
            }
            if !opts.dry_run {
                let kept = Self::delete_local(ws, base_record, opts.force || opts.reset)?;
                if !kept.is_empty() {
                    outcome.warnings.push(format!(
                        "{path}: deleted on the server; kept what confed did not put in its \
                         sidecar: {}",
                        kept.join(", ")
                    ));
                }
            }
            self.progress.item(&path);
            outcome.deleted.push(PageChange {
                page_id: remote_page.page_id.clone(),
                path,
                title: remote_page.title.clone(),
                from_version: base_record.map(|b| b.version),
                to_version: None,
                ops: Vec::new(),
                parent: None,
            });
            return Ok(());
        }

        let Some(placement) = view.placements.get(&remote_page.page_id) else {
            return Ok(());
        };
        let writes = match &action {
            PullAction::Nothing | PullAction::Delete => false,
            PullAction::Blocked(_) => opts.force || opts.reset,
            _ => true,
        };
        if !writes {
            return Ok(());
        }

        // A file saved during the pull is local work (ADR-0013#d224)
        let stays = base_record.is_none_or(|b| b.local_path == placement.path)
            && local.is_none_or(|l| l.path == placement.path);
        if stays && !(opts.force || opts.reset || opts.dry_run) {
            let path = placement.path.as_str();
            let now = std::fs::read_to_string(ws.absolute(path))
                .ok()
                .and_then(|text| crate::frontmatter::parse(&text, path).ok());
            let changed = match (local, &now) {
                (Some(scanned), Some(now)) => !now.matches_hash(&scanned.content_hash),
                (Some(_), None) => false,
                (None, now) => now.is_some() && matches!(action, PullAction::Create),
            };
            if changed {
                outcome.warnings.push(format!(
                    "{path}: saved while this pull ran, so it was not overwritten; pull again to \
                     bring in the server's version"
                ));
                return Ok(());
            }
        }

        // A guard: no page lands on another page's file (ADR-0013#d225)
        if !(stays || opts.force || opts.reset || opts.dry_run) {
            let path = placement.path.as_str();
            let other = std::fs::read_to_string(ws.absolute(path))
                .ok()
                .and_then(|text| crate::frontmatter::parse(&text, path).ok())
                .and_then(|file| file.frontmatter.page_id().map(str::to_string))
                .filter(|id| {
                    *id != remote_page.page_id && view.base_by_id.contains_key(id.as_str())
                });
            if let Some(other) = other {
                let dirty = view
                    .status_by_id
                    .get(other.as_str())
                    .is_some_and(|s| s.local_dirty);
                let staying = view.placements.get(&other).is_some_and(|p| p.path == path);
                if dirty || staying {
                    outcome.warnings.push(format!(
                        "{path}: not overwritten with page {} (\"{}\"): the file is page \
                         {other}'s{}; pull again once that is settled",
                        remote_page.page_id,
                        remote_page.title,
                        if dirty { ", with local changes" } else { "" }
                    ));
                    return Ok(());
                }
            }
        }

        // The sidecar moves first, so an interrupted pull can finish (ADR-0013#d226)
        let moved_from = base_record
            .map(|b| b.local_path.as_str())
            .filter(|old| *old != placement.path && !opts.dry_run);
        let mut displaced = false;
        if let Some(old) = moved_from {
            let page = remote_page.page_id.as_str();
            let old_sidecar = paths::sidecar_for(old);
            let new_sidecar = paths::sidecar_for(&placement.path);
            displaced =
                view.placements
                    .iter()
                    .any(|(id, p)| id != page && p.sidecar == old_sidecar)
                    || view.base.iter().any(|b| {
                        b.page_id != page && paths::sidecar_for(&b.local_path) == new_sidecar
                    });
            if displaced {
                for mut record in ws.state().page_attachments(page)? {
                    record.downloaded = false;
                    ws.state().upsert_attachment(&record)?;
                }
            } else {
                move_sidecar(&ws.absolute(&old_sidecar), &ws.absolute(&new_sidecar));
            }
        }

        match action {
            PullAction::Nothing | PullAction::Delete => return Ok(()),
            PullAction::Create | PullAction::Overwrite | PullAction::Blocked(_) => {
                let change =
                    Self::write_page(ws, &remote_page, placement, local, view.render, opts, None)?;
                if base_record.is_some() {
                    outcome.updated.push(change);
                } else {
                    outcome.created.push(change);
                }
            }
            PullAction::Merge => {
                let (change, conflicted) = self.merge_page(
                    ws,
                    &remote_page,
                    placement,
                    local,
                    base_record,
                    view.render,
                    opts,
                )?;
                if conflicted {
                    outcome.conflicted.push(change);
                } else {
                    outcome.merged.push(change);
                }
            }
        }

        // Two files must never name one page (ADR-0013#d227)
        if let Some(old) = moved_from {
            outcome.moved.push(MovedPage {
                page_id: remote_page.page_id.clone(),
                from: old.to_string(),
                to: placement.path.clone(),
            });
            let left = ws.absolute(old);
            if !view.claimed.contains(&old) && left.exists() {
                let _ = std::fs::remove_file(&left);
            }
            if let Some(parent) = left.parent() {
                prune_empty_dirs(ws.root(), parent);
            }
        }

        // A destructive flag still says what it discarded (ADR-0013#d228)
        if (opts.reset || opts.force)
            && view
                .status_by_id
                .get(remote_page.page_id.as_str())
                .is_some_and(|s| s.local_dirty)
        {
            outcome.discarded.push(PageChange {
                page_id: remote_page.page_id.clone(),
                path: placement.path.clone(),
                title: remote_page.title.clone(),
                from_version: base_record.map(|b| b.version),
                to_version: Some(remote_page.version),
                ops: Vec::new(),
                parent: None,
            });
        }

        self.progress.item(&placement.path);

        if opts.with_attachments && !opts.dry_run {
            let synced = self
                .sync_attachments(ws, &remote_page.page_id, &placement.path, opts, displaced)
                .await?;
            outcome.attachments_downloaded += synced.downloaded;
            outcome.attachments_removed += synced.removed;
            outcome.warnings.extend(synced.warnings);
        }
        if opts.with_comments && !opts.dry_run {
            Self::write_comments_sidecar(
                ws,
                &remote_page.page_id,
                &remote_page.title,
                &placement.path,
                !opts.reset,
            )?;
        }

        if let (Some(old), true) = (moved_from, displaced) {
            let old_sidecar = paths::sidecar_for(old);
            if !view.claimed_sidecars.contains(&old_sidecar.as_str()) {
                move_sidecar(
                    &ws.absolute(&old_sidecar),
                    &ws.absolute(&paths::sidecar_for(&placement.path)),
                );
            }
        }
        Ok(())
    }

    /// Pages pull had nothing to write still need their sidecar looked after.
    async fn tend_unpulled_sidecars(
        &self,
        ws: &mut Workspace,
        opts: &PullOptions,
        view: &PullView<'_>,
        handled: &[String],
        outcome: &mut PullOutcome,
    ) -> Result<()> {
        // Sidecars change without the page changing (ADR-0013#d229)
        for record in ws.state().all_pages()? {
            if self.interrupt.requested() {
                outcome.interrupted = true;
                break;
            }
            if handled.contains(&record.page_id)
                || !Self::in_scope(&opts.scope, view.placements, &record.page_id)
            {
                continue;
            }
            let path = record.local_path.clone();
            let mut extras: Vec<String> = Vec::new();
            if opts.with_attachments && ws.absolute(&path).is_file() {
                let changed = if opts.dry_run {
                    Self::attachments_differ(ws, &record.page_id, &path, opts)?
                } else {
                    let synced = self
                        .sync_attachments(ws, &record.page_id, &path, opts, false)
                        .await?;
                    outcome.attachments_downloaded += synced.downloaded;
                    outcome.attachments_removed += synced.removed;
                    outcome.warnings.extend(synced.warnings);
                    synced.changed
                };
                if changed {
                    extras.push(Extra::Attachments.name().to_string());
                }
            }
            let comments_changed = if opts.dry_run {
                opts.with_comments && !sidecar_is_current(ws, &record.page_id, &path)?
            } else {
                Self::ensure_storage_copy(ws, &path, &record.storage_body)?;
                opts.with_comments
                    && Self::write_comments_sidecar(
                        ws,
                        &record.page_id,
                        &record.title,
                        &path,
                        !opts.reset,
                    )?
            };
            if comments_changed {
                extras.push(Extra::Comments.name().to_string());
            }
            if !extras.is_empty() {
                outcome.updated.push(PageChange {
                    page_id: record.page_id.clone(),
                    path,
                    title: record.title.clone(),
                    from_version: Some(record.version),
                    to_version: Some(record.version),
                    ops: extras,
                    parent: None,
                });
            }
        }
        Ok(())
    }

    /// Warn about comments that show or link a file their page lacks.
    fn warn_missing_comment_attachments(
        ws: &Workspace,
        opts: &PullOptions,
        view: &PullView<'_>,
        outcome: &mut PullOutcome,
    ) -> Result<()> {
        let touched: Vec<&str> = [&outcome.created, &outcome.updated, &outcome.merged]
            .into_iter()
            .flatten()
            .chain(&outcome.conflicted)
            .map(|change| change.page_id.as_str())
            .collect();
        if opts.with_attachments && opts.with_comments && (view.insist || !touched.is_empty()) {
            for record in ws.state().all_pages()? {
                let wanted = touched.contains(&record.page_id.as_str())
                    || (view.insist
                        && Self::in_scope(&opts.scope, view.placements, &record.page_id));
                if wanted {
                    outcome
                        .warnings
                        .extend(missing_comment_attachments(ws, &record)?);
                }
            }
        }
        Ok(())
    }

    /// Learn where files actually are.
    ///
    /// A page is identified by `page_id`, so a user is free to rename or move
    /// its file. Recording that choice here is what lets a later server-side
    /// rename leave their filename alone while still updating the title.
    pub(super) fn reconcile_paths(ws: &mut Workspace, files: &[LocalFile]) -> Result<()> {
        for local in files {
            let Some(page_id) = local.file.frontmatter.page_id() else {
                continue;
            };
            let Some(record) = ws.state().get_page(page_id)? else {
                continue;
            };
            if record.local_path == local.path {
                continue;
            }
            let slug = local
                .path
                .rsplit('/')
                .next()
                .and_then(|f| f.strip_suffix(".md"))
                .unwrap_or(&local.path)
                .to_string();

            tracing::debug!(
                target: "confed::sync",
                page = page_id, from = %record.local_path, to = %local.path,
                "page file was moved locally"
            );
            let mut updated = record;
            updated.local_path.clone_from(&local.path);
            updated.slug = slug;
            ws.state().upsert_page(&updated)?;
        }
        Ok(())
    }

    pub(super) fn plan_placements(
        remote: &[RemotePage],
        base: &[PageRecord],
    ) -> HashMap<String, Placement> {
        paths::plan_from_records(remote, base)
    }

    pub(super) fn in_scope(
        scope: &[String],
        placements: &HashMap<String, Placement>,
        page_id: &str,
    ) -> bool {
        if scope.is_empty() {
            return true;
        }
        if scope.iter().any(|s| s == page_id) {
            return true;
        }
        let Some(placement) = placements.get(page_id) else {
            return false;
        };
        scope
            .iter()
            .any(|pattern| path_matches(pattern, &placement.path))
    }

    /// Write a page file from the remote body, replacing whatever is there.
    pub(super) fn write_page(
        ws: &mut Workspace,
        remote: &RemotePage,
        placement: &Placement,
        local: Option<&LocalFile>,
        render: &Rendering,
        opts: &PullOptions,
        body_override: Option<String>,
    ) -> Result<PageChange> {
        let storage = remote.storage_body.clone().unwrap_or_default();
        let mut convert_opts = render.options(&placement.path);
        if opts.with_comments {
            convert_opts.inline_marks = inline_marks_for(ws, &remote.page_id)?;
        }
        let converted = confed_converter::storage_to_markdown(&storage, &convert_opts)?;

        let body = body_override.unwrap_or(converted.markdown);
        let file = Self::build_file(ws, remote, placement, local, body)?;
        let rendered = file.render()?;
        let from_version = ws.state().get_page(&remote.page_id)?.map(|p| p.version);

        if !opts.dry_run {
            write_atomic(&ws.absolute(&placement.path), &rendered)?;
            Self::record_base(
                ws,
                remote,
                placement,
                &file,
                &storage,
                &converted.block_map,
                SyncState::Clean,
                &render.ctx.users,
            )?;
        }

        Ok(PageChange {
            page_id: remote.page_id.clone(),
            path: placement.path.clone(),
            title: remote.title.clone(),
            from_version,
            to_version: Some(remote.version),
            ops: Vec::new(),
            parent: None,
        })
    }

    /// Take back the files that name a page and the version they were synced
    /// with, but that the state database has no record of: that version is
    /// recorded as their base, so a file as it was rendered is unchanged (or
    /// behind) and an edited one modified (or diverged, and merged) — nothing
    /// is overwritten. A version that cannot be read leaves the file as it
    /// was, untracked, for `pull --force`.
    async fn adopt_untracked(
        &self,
        ws: &mut Workspace,
        files: &[LocalFile],
    ) -> Result<Vec<String>> {
        let cache = ws.page_store().ok();
        let mut adopted = Vec::new();
        for local in files {
            let Some(managed) = local.file.frontmatter.managed.as_ref() else {
                continue;
            };
            let page_id = managed.page_id.as_str();
            let version = managed.version;
            if ws.state().get_page(page_id)?.is_some() {
                continue;
            }
            let Some(remote) = ws.state().get_remote(page_id)?.filter(|r| !r.deleted) else {
                continue;
            };
            let at = if remote.version == version && remote.storage_body.is_some() {
                Some(remote.clone())
            } else if let Some(body) = cache
                .as_ref()
                .and_then(|c| c.body(page_id, version).ok().flatten())
            {
                Some(RemotePage {
                    version,
                    storage_hash: Some(hash_str(&body)),
                    storage_body: Some(body),
                    ..remote.clone()
                })
            } else {
                match self
                    .client
                    .get_page_at_version(&PageId::new(page_id), version)
                    .await
                {
                    Ok(page) => Some(RemotePage {
                        title: page.summary.title.clone(),
                        parent_id: page.summary.parent_id.as_ref().map(|p| p.0.clone()),
                        version,
                        labels: page
                            .summary
                            .labels
                            .clone()
                            .unwrap_or_else(|| remote.labels.clone()),
                        storage_hash: Some(hash_str(&page.body_storage)),
                        storage_body: Some(page.body_storage),
                        ..remote.clone()
                    }),
                    Err(e) => {
                        tracing::debug!(
                            target: "confed::sync",
                            page = %page_id, version, error = %with_causes(&e),
                            "version of an untracked file could not be read"
                        );
                        None
                    }
                }
            };
            let Some(at) = at else { continue };
            let storage = at.storage_body.clone().unwrap_or_default();
            let opts = page_convert_options(ws, &local.path)?;
            let converted = confed_converter::storage_to_markdown(&storage, &opts)?;
            let placement = Placement {
                path: local.path.clone(),
                slug: local
                    .path
                    .rsplit('/')
                    .next()
                    .and_then(|f| f.strip_suffix(".md"))
                    .unwrap_or(&local.path)
                    .to_string(),
                sidecar: paths::sidecar_for(&local.path),
            };
            let as_rendered =
                Self::build_file(ws, &at, &placement, Some(local), converted.markdown)?;
            Self::record_base(
                ws,
                &at,
                &placement,
                &as_rendered,
                &storage,
                &converted.block_map,
                SyncState::Clean,
                &opts.users,
            )?;
            adopted.push(local.path.clone());
        }
        Ok(adopted)
    }

    pub(super) fn build_file(
        ws: &Workspace,
        remote: &RemotePage,
        placement: &Placement,
        local: Option<&LocalFile>,
        body: String,
    ) -> Result<MarkdownFile> {
        let attachments = attachments::to_refs(&ws.state().page_attachments(&remote.page_id)?);
        let managed = Managed {
            schema: crate::frontmatter::SCHEMA_VERSION,
            page_id: remote.page_id.clone(),
            space_key: ws.space_key().unwrap_or_default(),
            version: remote.version,
            status: remote.status.clone(),
            position: remote.position,
            created: remote.created_at.clone(),
            updated: remote.updated_at.clone(),
            author: remote.author.clone(),
            attachments,
        };
        let _ = placement;
        Ok(MarkdownFile::new(
            Frontmatter {
                title: remote.title.clone(),
                labels: remote.labels.clone(),
                parent_id: remote.parent_id.clone(),
                managed: Some(managed),
                extra: local
                    .map(|l| l.file.frontmatter.extra.clone())
                    .unwrap_or_default(),
            },
            body,
        ))
    }

    /// Keep the page's Confluence markup next to its Markdown. It is what the
    /// Markdown was rendered from and what a push patches, so it is the thing to
    /// read when a conversion looks wrong.
    pub(super) fn write_storage_copy(ws: &Workspace, page_path: &str, storage: &str) -> Result<()> {
        write_atomic(
            &ws.absolute(&paths::storage_file_for(page_path)),
            &storage_file_text(storage),
        )
    }

    /// Write the markup copy only when it is missing or out of date.
    ///
    /// This is what backfills a workspace that was pulled before confed kept the
    /// copy, and what restores one somebody deleted — without rewriting every
    /// page's file, and its mtime, on every pull.
    pub(super) fn ensure_storage_copy(
        ws: &Workspace,
        page_path: &str,
        storage: &str,
    ) -> Result<()> {
        let path = ws.absolute(&paths::storage_file_for(page_path));
        let text = storage_file_text(storage);
        if std::fs::read_to_string(&path).is_ok_and(|existing| existing == text) {
            return Ok(());
        }
        write_atomic(&path, &text)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "each is one input of the page in hand"
    )]
    pub(super) fn record_base(
        ws: &mut Workspace,
        remote: &RemotePage,
        placement: &Placement,
        file: &MarkdownFile,
        storage: &str,
        block_map: &BlockMap,
        sync_state: SyncState,
        users: &HashMap<String, confed_converter::UserLink>,
    ) -> Result<()> {
        Self::write_storage_copy(ws, &placement.path, storage)?;
        ws.state().upsert_page(&PageRecord {
            page_id: remote.page_id.clone(),
            title: remote.title.clone(),
            slug: placement.slug.clone(),
            local_path: placement.path.clone(),
            parent_id: remote.parent_id.clone(),
            position: remote.position,
            version: remote.version,
            status: remote.status.clone(),
            labels: remote.labels.clone(),
            author: remote.author.clone(),
            created_at: remote.created_at.clone(),
            updated_at: remote.updated_at.clone(),
            storage_body: storage.to_string(),
            storage_hash: hash_str(storage),
            markdown_hash: file.content_hash(),
            block_map: serde_json::to_string(block_map).ok(),
            sync_state,
            synced_at: now(),
            render_key: render_key(storage, users),
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "each is one input of the page in hand"
    )]
    #[expect(clippy::too_many_lines, reason = "one step after another")]
    pub(super) fn merge_page(
        &self,
        ws: &mut Workspace,
        remote: &RemotePage,
        placement: &Placement,
        local: Option<&LocalFile>,
        base_record: Option<&PageRecord>,
        render: &Rendering,
        opts: &PullOptions,
    ) -> Result<(PageChange, bool)> {
        let (Some(local), Some(base_record)) = (local, base_record) else {
            let change = Self::write_page(ws, remote, placement, local, render, opts, None)?;
            return Ok((change, false));
        };

        let convert_opts = render.options(&placement.path);
        let base_md =
            confed_converter::storage_to_markdown(&base_record.storage_body, &convert_opts)?;
        let remote_storage = remote.storage_body.clone().unwrap_or_default();
        let remote_md = confed_converter::storage_to_markdown(&remote_storage, &convert_opts)?;

        let label = RemoteLabel {
            version: Some(remote.version),
            author: remote.author.clone(),
            when: remote.updated_at.clone(),
        };
        let merged = merge::merge_bodies(
            &base_md.markdown,
            &local.file.body,
            &remote_md.markdown,
            &label,
        );
        let conflicted = merged.is_conflicted();

        let labels = merge::merge_labels(
            &base_record.labels,
            &local.file.frontmatter.labels,
            &remote.labels,
        );
        let title = match merge::merge_scalar(
            &base_record.title,
            &local.file.frontmatter.title,
            &remote.title,
        ) {
            ScalarMerge::Value(v) => v,
            ScalarMerge::Conflict { ours, theirs } => {
                tracing::warn!(
                    target: "confed::sync",
                    page = %remote.page_id, %ours, %theirs, "title changed on both sides"
                );
                self.note(format!(
                    "{}: the title was changed here (\"{ours}\") and on the server \
                     (\"{theirs}\"); the merge kept yours, and pushing it renames the page",
                    placement.path
                ));
                ours
            }
        };

        let mut file = Self::build_file(
            ws,
            remote,
            placement,
            Some(local),
            merged.text().to_string(),
        )?;
        let parent_id = match merge::merge_scalar(
            &base_record.parent_id,
            &local.file.frontmatter.parent_id,
            &remote.parent_id,
        ) {
            ScalarMerge::Value(v) => v,
            ScalarMerge::Conflict { ours, theirs } => {
                tracing::warn!(
                    target: "confed::sync",
                    page = %remote.page_id, ?ours, ?theirs, "parent changed on both sides"
                );
                self.note(format!(
                    "{}: the page was moved here and on the server; the merge kept your \
                     parent, and pushing it moves the page there",
                    placement.path
                ));
                ours
            }
        };
        file.frontmatter.title = title;
        file.frontmatter.labels = labels;
        file.frontmatter.parent_id = parent_id;
        // In a conflicted file, placing a comment would be a guess (ADR-0013#d230)
        file.marks = if conflicted {
            local.file.drafts().cloned().collect()
        } else {
            local.file.marks.clone()
        };
        let rendered = file.render()?;

        // The base is the remote's text, so the local half gets pushed (ADR-0013#d231)
        let base_file = Self::build_file(
            ws,
            remote,
            placement,
            Some(local),
            remote_md.markdown.clone(),
        )?;

        if !opts.dry_run {
            write_atomic(&ws.absolute(&placement.path), &rendered)?;
            let state = if conflicted {
                SyncState::Conflicted
            } else {
                SyncState::Clean
            };
            Self::record_base(
                ws,
                remote,
                placement,
                &base_file,
                &remote_storage,
                &remote_md.block_map,
                state,
                &render.ctx.users,
            )?;
            ws.state().log(
                "pull-merge",
                Some(&remote.page_id),
                Some(base_record.version),
                Some(remote.version),
                if conflicted { "conflict" } else { "merged" },
                None,
            )?;
        }

        Ok((
            PageChange {
                page_id: remote.page_id.clone(),
                path: placement.path.clone(),
                title: remote.title.clone(),
                from_version: Some(base_record.version),
                to_version: Some(remote.version),
                ops: Vec::new(),
                parent: None,
            },
            conflicted,
        ))
    }

    /// Remove a page deleted on the server: its file, and from its sidecar
    /// what confed put there. Anything else in the sidecar — a file dropped in
    /// and never pushed, an attachment edited since it was downloaded — is
    /// local work: it stays, and its workspace path is returned for a warning.
    /// `discard` (`--force`, `--reset`) removes the whole sidecar.
    pub(super) fn delete_local(
        ws: &mut Workspace,
        base: Option<&PageRecord>,
        discard: bool,
    ) -> Result<Vec<String>> {
        let Some(base) = base else {
            return Ok(Vec::new());
        };
        let path = ws.absolute(&base.local_path);
        if path.exists() {
            std::fs::remove_file(&path)
                .map_err(|e| ConfedError::io(format!("removing {}", path.display()), e))?;
        }
        let sidecar_rel = paths::sidecar_for(&base.local_path);
        let sidecar = ws.absolute(&sidecar_rel);
        let mut kept = Vec::new();
        if sidecar.is_dir() && discard {
            let _ = std::fs::remove_dir_all(&sidecar);
        } else if sidecar.is_dir() {
            let attachments = ws.state().page_attachments(&base.page_id)?;
            let removed = ws.state().removed_attachments(&base.page_id)?;
            let entries = std::fs::read_dir(&sidecar)
                .map_err(|e| ConfedError::io(format!("reading {}", sidecar.display()), e))?;
            for entry in entries.filter_map(std::result::Result::ok) {
                let name = entry.file_name().to_string_lossy().into_owned();
                let file = entry.path();
                let ours = file.is_file()
                    && (name == paths::STORAGE_FILENAME
                        || name == crate::comments::COMMENTS_FILENAME
                        || attachments::is_partial(&name)
                        || {
                            let hash = attachments::file_sha256(&file).ok();
                            attachments.iter().any(|a| {
                                a.filename == name && a.sha256.is_some() && a.sha256 == hash
                            }) || removed.iter().any(|r| {
                                r.filename == name && r.sha256.is_some() && r.sha256 == hash
                            })
                        });
                if ours {
                    let _ = std::fs::remove_file(&file);
                } else {
                    kept.push(format!("{sidecar_rel}/{name}"));
                }
            }
            let _ = std::fs::remove_dir(&sidecar);
            kept.sort();
        }
        let children = ws.absolute(&paths::children_dir(&base.local_path));
        if children.is_dir()
            && std::fs::read_dir(&children).map_or(1, std::iter::Iterator::count) == 0
        {
            let _ = std::fs::remove_dir(&children);
        }
        if let Some(parent) = path.parent() {
            prune_empty_dirs(ws.root(), parent);
        }
        ws.state().delete_page(&base.page_id)?;
        Ok(kept)
    }

    /// Bring a page's sidecar, and the `attachments` its file lists, in line
    /// with the attachments in the state: download what is new or has a new
    /// version, and remove the copy of what the server no longer has.
    ///
    /// A file in the sidecar that is not the copy confed last wrote there is
    /// local work. It is neither overwritten nor removed — the page's warning
    /// says so — unless the pull was told to discard local changes.
    ///
    /// `displaced` is for a page this pull moved to a path where its sidecar
    /// could not follow: what is there belongs to whichever page had the path
    /// before, so it is replaced rather than taken for this page's local work.
    pub(super) async fn sync_attachments(
        &self,
        ws: &mut Workspace,
        page_id: &str,
        page_path: &str,
        opts: &PullOptions,
        displaced: bool,
    ) -> Result<AttachmentSync> {
        let mut sync = AttachmentSync::default();
        let discard = opts.force || opts.reset || displaced;
        let restore = opts.reset;
        let sidecar = paths::sidecar_for(page_path);
        let dir = ws.absolute(&sidecar);
        let swept = attachments::remove_stale_partials(&dir);
        if swept > 0 {
            tracing::debug!(
                target: "confed::sync",
                page = %page_id, swept,
                "removed partial downloads left by an interrupted pull"
            );
        }

        // Download links are not stored, so they are asked for when needed (ADR-0013#d232)
        let wants = |ws: &Workspace| -> Result<bool> {
            Ok(ws
                .state()
                .page_attachments(page_id)?
                .iter()
                .any(|r| would_download(r, &dir.join(&r.filename), restore, discard)))
        };
        let mut listed = Vec::new();
        if wants(ws)? {
            match self.client.list_attachments(&PageId::new(page_id)).await {
                Ok(now) => {
                    Self::refresh_attachments(ws, page_id, &now)?;
                    listed = now;
                }
                Err(e) => sync.warnings.push(format!(
                    "{page_path}: its attachments could not be downloaded: {}",
                    ConfedError::from(e)
                )),
            }
        }

        for gone in ws.state().removed_attachments(page_id)? {
            let dest = dir.join(&gone.filename);
            // Only a copy confed wrote is confed's to remove (ADR-0013#d233)
            let ours = gone
                .sha256
                .as_deref()
                .filter(|_| attachments::is_storable(&gone.filename));
            if let (Some(written), true) = (ours, dest.is_file()) {
                let untouched = attachments::file_sha256(&dest).ok().as_deref() == Some(written);
                if untouched || discard {
                    std::fs::remove_file(&dest)
                        .map_err(|e| ConfedError::io(format!("removing {}", dest.display()), e))?;
                    sync.removed += 1;
                } else {
                    sync.warnings.push(format!(
                        "{sidecar}/{}: the attachment was deleted on the server, but the file \
                         here has changed since confed downloaded it, so it is kept — delete \
                         it, or `confed push` attaches it again",
                        gone.filename
                    ));
                }
            }
            ws.state()
                .forget_removed_attachment(page_id, &gone.filename)?;
        }

        for record in ws.state().page_attachments(page_id)? {
            let dest = dir.join(&record.filename);
            if !needs_download(&record, &dest, restore) {
                continue;
            }
            if !would_download(&record, &dest, restore, discard) {
                sync.warnings.push(format!(
                    "{sidecar}/{}: the server's version has not been downloaded here, and the \
                     file here is not a copy confed downloaded, so it is kept — `confed pull \
                     --force` on the page takes the server's, `confed push` uploads this one \
                     over it",
                    record.filename
                ));
                continue;
            }
            let Some(attachment) = listed.iter().find(|a| a.id.0 == record.attachment_id) else {
                continue;
            };
            std::fs::create_dir_all(&dir)
                .map_err(|e| ConfedError::io(format!("creating {}", dir.display()), e))?;
            // One failed download must not stop the pull (ADR-0013#d234)
            if let Err(e) = self.client.download_attachment(attachment, &dest).await {
                sync.warnings.push(format!(
                    "{sidecar}/{}: could not be downloaded: {}",
                    record.filename,
                    ConfedError::from(e)
                ));
                continue;
            }
            let mut updated = record.clone();
            updated.version = attachment.version;
            updated.downloaded = true;
            updated.sha256 = attachments::file_sha256(&dest).ok();
            updated.file_size = attachments::file_size(&dest);
            ws.state().upsert_attachment(&updated)?;
            sync.downloaded += 1;
        }

        let relisted = write_attachment_refs(ws, page_id, page_path)?;
        sync.changed = relisted || sync.downloaded > 0 || sync.removed > 0;
        Ok(sync)
    }

    /// Whether [`Self::sync_attachments`] would find something to do: what a
    /// dry run reports, without downloading or removing anything.
    pub(super) fn attachments_differ(
        ws: &Workspace,
        page_id: &str,
        page_path: &str,
        opts: &PullOptions,
    ) -> Result<bool> {
        let dir = ws.absolute(&paths::sidecar_for(page_path));
        let records = ws.state().page_attachments(page_id)?;
        let restore = opts.reset;
        let discard = opts.force || opts.reset;
        let removable = |gone: &crate::state::RemovedAttachment| {
            gone.sha256.is_some() && dir.join(&gone.filename).is_file()
        };
        Ok(ws
            .state()
            .removed_attachments(page_id)?
            .iter()
            .any(removable)
            || records
                .iter()
                .any(|r| would_download(r, &dir.join(&r.filename), restore, discard))
            || listed_attachments(ws, page_path)
                .is_some_and(|listed| !same_refs(&listed, &attachments::to_refs(&records))))
    }

    /// Bring a page's comment files in line with the comments in the state:
    /// the marks in the page body, then the sidecar.
    ///
    /// Returns whether the sidecar was showing something else than the server's
    /// comments — which is how a pull learns that a page's comments changed
    /// while the page did not. The file is written only when its text differs.
    pub(super) fn write_comments_sidecar(
        ws: &mut Workspace,
        page_id: &str,
        title: &str,
        page_path: &str,
        keep_drafts: bool,
    ) -> Result<bool> {
        sync_marks(ws, page_id, page_path)?;
        Self::reanchor_inline_comments(ws, page_id, page_path)?;
        let records = render_comment_bodies(ws, page_id, page_path)?;
        let path = ws
            .absolute(&paths::sidecar_for(page_path))
            .join(comments::COMMENTS_FILENAME);
        let on_disk = std::fs::read_to_string(&path).ok();
        let existing = on_disk.as_deref().map(comments::parse).unwrap_or_default();
        let changed = !comments::is_current(&existing, &records);

        // Unsent work survives a refresh, except under `--reset` (ADR-0013#d235)
        let unsent = existing.drafts().count() + existing.resolve_requests.len();
        let (drafts, requests): (Vec<comments::SidecarComment>, Vec<String>) = if keep_drafts {
            let open = |id: &String| records.iter().any(|r| &r.comment_id == id && !r.resolved);
            (
                existing.drafts().cloned().collect(),
                existing
                    .resolve_requests
                    .iter()
                    .filter(|id| open(id))
                    .cloned()
                    .collect(),
            )
        } else {
            (Vec::new(), Vec::new())
        };

        let nothing_to_show = records.is_empty() && drafts.is_empty() && requests.is_empty();
        if nothing_to_show && !changed && unsent == 0 {
            return Ok(false);
        }
        let text = comments::render_with_requests(page_id, title, &records, &drafts, &requests);
        if on_disk.as_deref() != Some(text.as_str()) {
            write_atomic(&path, &text)?;
        }
        Ok(changed)
    }

    /// Re-locate every inline comment's anchor in the page's current text.
    ///
    /// Anchors are stored rather than embedded in the body, so an edit can move
    /// or destroy the text a comment points at. Anything that cannot be located
    /// confidently is flagged `orphaned` instead of being attached to the wrong
    /// sentence — and never deleted, on either side.
    pub(super) fn reanchor_inline_comments(
        ws: &mut Workspace,
        page_id: &str,
        path: &str,
    ) -> Result<usize> {
        let records = ws.state().page_comments(page_id)?;
        if !records.iter().any(|c| c.kind == "inline") {
            return Ok(0);
        }
        let Ok(content) = std::fs::read_to_string(ws.absolute(path)) else {
            return Ok(0);
        };
        let body = crate::frontmatter::split(&content).map_or(content.as_str(), |(_, b)| b);
        let body = &marks::strip(body).body;
        let synced = ws.state().get_page(page_id)?.map(|p| p.storage_body);

        let mut orphaned = 0;
        for record in records
            .into_iter()
            .filter(|c| c.kind == "inline" && c.parent_comment_id.is_none())
        {
            let Some(stored) = record.anchor.as_deref() else {
                continue;
            };
            let Ok(anchor) = serde_json::from_str::<confed_api::InlineAnchor>(stored) else {
                continue;
            };

            // A comment off the page is not found again by text (ADR-0013#d236)
            if super::inline_marks::marker_gone(synced.as_deref(), &anchor) {
                orphaned += 1;
                if !anchor.orphaned {
                    let mut updated = record;
                    let flagged = confed_api::InlineAnchor {
                        orphaned: true,
                        ..anchor
                    };
                    updated.anchor = serde_json::to_string(&flagged).ok();
                    ws.state().upsert_comment(&updated)?;
                }
                continue;
            }
            let result = crate::reanchor::reanchor(&anchor, body);
            if result.is_orphaned() {
                orphaned += 1;
                tracing::debug!(
                    target: "confed::sync",
                    page = page_id, comment = %record.comment_id, text = %anchor.text,
                    "inline comment anchor could not be located"
                );
            }
            if result.anchor != anchor {
                let mut updated = record;
                updated.anchor = serde_json::to_string(&result.anchor).ok();
                ws.state().upsert_comment(&updated)?;
            }
        }
        Ok(orphaned)
    }
}
