use super::SyncEngine;
use crate::error::{ConfedError, Result};
use crate::pagestore::PageStore;
use crate::state::{hash_str, now, AttachmentRecord, CommentRecord, RemotePage, StateDb};
use crate::workspace::Workspace;
use crate::{attachments, worktree};
use confed_api::{BodyFormat, Comment, CommentKind, Page, PageId, PageSummary};
use futures::stream::{FuturesUnordered, StreamExt};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Workspace setting holding when the stored comments were last known to be current, as an RFC
/// 3339 time. The next check for changed comments asks from here.
pub const COMMENTS_CHECKED_AT_KEY: &str = "comments_checked_at";

/// The same for the stored attachment lists.
pub const ATTACHMENTS_CHECKED_AT_KEY: &str = "attachments_checked_at";

// Covers the server's search index catching up with an edit (ADR-0021#d81)
pub(super) const CHECK_OVERLAP_MINUTES: u32 = 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Extra {
    Attachments,
    Comments,
}

impl Extra {
    pub(super) fn name(self) -> &'static str {
        match self {
            Extra::Attachments => "attachments",
            Extra::Comments => "comments",
        }
    }

    pub(super) fn mark_key(self) -> &'static str {
        match self {
            Extra::Attachments => ATTACHMENTS_CHECKED_AT_KEY,
            Extra::Comments => COMMENTS_CHECKED_AT_KEY,
        }
    }
}

pub(super) const CONTAINED_PAGES_KEY: &str = "contained_pages";

/// Ids of the pages the last listing found in a container (a Cloud folder, whiteboard or
/// database). They show no parent page, yet are not at the top of the space.
///
/// # Errors
///
/// The state database cannot be read.
pub fn contained_pages(ws: &Workspace) -> Result<HashSet<String>> {
    Ok(ws
        .state()
        .get_meta(CONTAINED_PAGES_KEY)?
        .and_then(|json| serde_json::from_str::<Vec<String>>(&json).ok())
        .unwrap_or_default()
        .into_iter()
        .collect())
}

/// What a fetch covers. The default is the whole space.
#[derive(Clone, Debug, Default)]
pub struct FetchOptions {
    /// Restrict to these page ids; empty means the whole space.
    pub pages: Vec<String>,
    /// Only consider pages modified at or after this timestamp, as the server writes them.
    pub since: Option<String>,
    /// Mark pages deleted even when the server says most of the space is gone, which is
    /// otherwise refused as more likely a wrong server.
    pub allow_mass_delete: bool,
}

const MASS_DELETE_MIN: usize = 5;

impl FetchOptions {
    fn wants(&self, summary: &PageSummary) -> bool {
        let named = self.pages.is_empty() || self.pages.contains(&summary.id.0);
        let too_old = self
            .since
            .as_deref()
            .is_some_and(|since| summary.updated_at.as_deref().is_some_and(|u| u < since));
        named && !too_old
    }
}

/// What a fetch did.
#[derive(Clone, Debug, Default, Serialize)]
pub struct FetchOutcome {
    /// Stopped by Ctrl-C: what is listed was done, and the rest is left for the next run. Only
    /// in the JSON when true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    /// Pages whose content was downloaded.
    pub fetched: usize,
    /// Pages whose stored or cached content was already current.
    pub unchanged: usize,
    /// Pages whose content came from `.pages.db` instead of the network.
    pub from_cache: usize,
    /// Ids of pages newly found gone from the server or from this workspace's scope.
    pub deleted_on_remote: Vec<String>,
    /// Pages, or parts of them, that could not be read; what was stored is kept.
    pub failed: Vec<FailedPage>,
    /// True when an interrupted fetch was continued rather than restarted.
    pub resumed: bool,
    /// Pages at an unchanged version whose comments were read again.
    pub comments_refreshed: usize,
    /// Of those, the pages whose comments turned out to have changed.
    pub comments_changed: Vec<String>,
    /// Why the server could not be asked which comments changed, when it could not. Comments of
    /// unchanged pages may then be out of date.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment_check_failed: Option<String>,
    /// Pages at an unchanged version whose attachments were listed again.
    pub attachments_refreshed: usize,
    /// Of those, the pages whose attachments turned out to have changed.
    pub attachments_changed: Vec<String>,
    /// Why the server could not be asked which attachments changed, when it could not.
    /// Attachments of unchanged pages may then be out of date.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachment_check_failed: Option<String>,
    /// Pages under something confed does not sync (a Cloud folder, whiteboard or database):
    /// title and the kind of container. They are placed as top-level pages.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub under_containers: Vec<(String, String)>,
}

impl FetchOutcome {
    /// What to tell the user when the comment check failed.
    #[must_use]
    pub fn comment_check_warning(&self) -> Option<String> {
        let reason = self.comment_check_failed.as_deref()?;
        Some(format!(
            "could not ask the server which comments changed ({reason}); comments of pages \
             that did not change themselves may be out of date — `confed pull <page>` or \
             `confed comment list <page> --refresh` re-reads a page's"
        ))
    }

    /// What to tell the user when the attachment check failed.
    #[must_use]
    pub fn attachment_check_warning(&self) -> Option<String> {
        let reason = self.attachment_check_failed.as_deref()?;
        Some(format!(
            "could not ask the server which attachments changed ({reason}); attachments of \
             pages that did not change themselves may be out of date — `confed pull <page>` \
             lists a page's again"
        ))
    }

    /// What a command that fetches before showing something must say, so that it does not pass
    /// for current: pages that could not be read, a fetch cut short, and
    /// [`Self::check_warnings`].
    #[must_use]
    pub fn staleness_warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.interrupted {
            out.push("the fetch was stopped part-way; what is shown is partly older".to_string());
        }
        if !self.failed.is_empty() {
            let names: Vec<&str> = self.failed.iter().map(|f| f.title.as_str()).collect();
            out.push(format!(
                "{} could not be read from the server, and {} shown as of the last fetch: {}",
                if self.failed.len() == 1 {
                    "1 page"
                } else {
                    "some pages"
                },
                if self.failed.len() == 1 { "is" } else { "are" },
                names.join(", ")
            ));
        }
        out.extend(self.check_warnings());
        out
    }

    /// Warnings for whoever reports a fetch: the checks that failed, and pages under something
    /// confed does not sync.
    #[must_use]
    pub fn check_warnings(&self) -> Vec<String> {
        let containers = (!self.under_containers.is_empty()).then(|| {
            let mut kinds: Vec<&str> = self
                .under_containers
                .iter()
                .map(|(_, k)| k.as_str())
                .collect();
            kinds.sort_unstable();
            kinds.dedup();
            let names: Vec<&str> = self
                .under_containers
                .iter()
                .take(5)
                .map(|(title, _)| title.as_str())
                .collect();
            format!(
                "{} sit under a {} confed does not sync, and {} placed at the top of the \
                 workspace: {}{}",
                if self.under_containers.len() == 1 {
                    "1 page".to_string()
                } else {
                    format!("{} pages", self.under_containers.len())
                },
                kinds.join(" or "),
                if self.under_containers.len() == 1 {
                    "is"
                } else {
                    "are"
                },
                names.join(", "),
                if self.under_containers.len() > 5 {
                    ", …"
                } else {
                    ""
                }
            )
        });
        self.attachment_check_warning()
            .into_iter()
            .chain(self.comment_check_warning())
            .chain(containers)
            .collect()
    }
}

/// A page an operation failed for, wholly or in part.
#[derive(Clone, Debug, Serialize)]
pub struct FailedPage {
    /// The page's id; empty when the failure is of no single page, or the page has none yet.
    pub page_id: String,
    /// The page's title; empty when it is not known.
    pub title: String,
    /// What went wrong, for a person.
    pub error: String,
    /// The page's file, where a push failed and the file is known; else empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
}

// A failed request is not "this page has none" (ADR-0021#d80)
pub(super) type Listed<T> = std::result::Result<Vec<T>, String>;

pub(super) struct FetchedPage {
    pub(super) page: Page,
    pub(super) attachments: Listed<confed_api::Attachment>,
    pub(super) comments: Listed<Comment>,
}

pub(super) enum Fetched {
    Page(Box<FetchedPage>),
    Extras {
        attachments: Option<Listed<confed_api::Attachment>>,
        comments: Option<Listed<Comment>>,
    },
}

pub(super) struct FetchWork {
    pub(super) page_id: String,
    pub(super) body: bool,
    pub(super) attachments: bool,
    pub(super) comments: bool,
}

impl FetchWork {
    pub(super) fn owed(page_id: String, needs: &[String]) -> Self {
        let has = |need: &str| needs.iter().any(|n| n == need);
        Self {
            body: has("body"),
            attachments: has(Extra::Attachments.name()),
            comments: has(Extra::Comments.name()),
            page_id,
        }
    }
}

#[derive(Default)]
pub(super) struct ExtrasRead {
    pub(super) attachments: Vec<String>,
    pub(super) comments: Vec<String>,
}

#[derive(Default)]
pub(super) struct FetchTally {
    pub(super) interrupted: bool,
    pub(super) fetched: usize,
    pub(super) read: ExtrasRead,
    pub(super) attachments_refreshed: usize,
    pub(super) attachments_changed: Vec<String>,
    pub(super) comments_refreshed: usize,
    pub(super) comments_changed: Vec<String>,
    pub(super) failed: Vec<FailedPage>,
}

pub(super) enum Voucher {
    State,
    // Only the state's own mark vouches for copies it already had (ADR-0021#d81)
    Cache {
        own_attachments: bool,
        own_comments: bool,
    },
    Nobody,
}

pub(super) struct ExtraCheck {
    pub(super) extra: Extra,
    pub(super) state_mark: Option<chrono::DateTime<chrono::Utc>>,
    pub(super) cache_mark: Option<chrono::DateTime<chrono::Utc>>,
    pub(super) covered: Vec<String>,
    pub(super) uncovered: Vec<String>,
    pub(super) oldest_mark: Option<chrono::DateTime<chrono::Utc>>,
    pub(super) checked: bool,
    pub(super) failed: Option<String>,
}

impl ExtraCheck {
    pub(super) fn new(extra: Extra, state: &StateDb, cache: Option<&PageStore>) -> Result<Self> {
        let cached = cache.and_then(|c| match extra {
            Extra::Attachments => c.attachments_checked_at().ok().flatten(),
            Extra::Comments => c.comments_checked_at().ok().flatten(),
        });
        Ok(Self {
            extra,
            state_mark: state
                .get_meta(extra.mark_key())?
                .and_then(|m| trusted_mark(&m)),
            cache_mark: cached.and_then(|m| trusted_mark(&m)),
            covered: Vec::new(),
            uncovered: Vec::new(),
            oldest_mark: None,
            checked: false,
            failed: None,
        })
    }

    pub(super) fn place(&mut self, page_id: &str, voucher: &Voucher) {
        let mark = match voucher {
            Voucher::State => self.state_mark,
            Voucher::Cache {
                own_attachments,
                own_comments,
            } => {
                let own = match self.extra {
                    Extra::Attachments => *own_attachments,
                    Extra::Comments => *own_comments,
                };
                match (self.cache_mark, self.state_mark) {
                    (Some(c), Some(s)) => Some(c.min(s)),
                    (Some(c), None) if !own => Some(c),
                    _ => None,
                }
            }
            Voucher::Nobody => None,
        };
        match mark {
            Some(mark) => {
                self.oldest_mark = Some(self.oldest_mark.map_or(mark, |o| o.min(mark)));
                self.covered.push(page_id.to_string());
            }
            None => self.uncovered.push(page_id.to_string()),
        }
    }
}

// Cloud gives authors by account id (SPEC-0002#s36)
pub(super) fn author_name(ws: &Workspace, author: Option<String>) -> Option<String> {
    let id = author?;
    match ws.state().get_user(&id) {
        Ok(Some(user)) if !user.display_name.trim().is_empty() => Some(user.display_name),
        _ => Some(id),
    }
}

pub(super) fn comment_record(page_id: &str, comment: &Comment) -> CommentRecord {
    CommentRecord {
        comment_id: comment.id.0.clone(),
        page_id: page_id.to_string(),
        parent_comment_id: comment.parent_comment_id.as_ref().map(|c| c.0.clone()),
        kind: match comment.kind {
            CommentKind::Footer => "footer".into(),
            CommentKind::Inline => "inline".into(),
        },
        author: comment.author.clone(),
        created_at: comment.created_at.clone(),
        body_storage: Some(comment.body_storage.clone()),
        body_markdown: confed_converter::storage_fragment_to_markdown(&comment.body_storage)
            .unwrap_or_else(|_| comment.body_storage.clone()),
        resolved: comment.resolved,
        anchor: comment
            .anchor
            .as_ref()
            .and_then(|a| serde_json::to_string(a).ok()),
        synced_at: Some(now()),
    }
}

pub(super) fn marker_ref(record: &CommentRecord) -> Option<String> {
    let anchor: confed_api::InlineAnchor = serde_json::from_str(record.anchor.as_deref()?).ok()?;
    anchor.marker_ref
}

pub(super) fn same_comments(before: &[CommentRecord], after: &[CommentRecord]) -> bool {
    let key = |records: &[CommentRecord]| {
        let mut keys: Vec<_> = records
            .iter()
            .map(|r| {
                (
                    r.comment_id.clone(),
                    r.parent_comment_id.clone(),
                    r.kind.clone(),
                    r.resolved,
                    r.body_storage.clone(),
                )
            })
            .collect();
        keys.sort();
        keys
    };
    key(before) == key(after)
}

pub(super) fn same_attachments(before: &[AttachmentRecord], after: &[AttachmentRecord]) -> bool {
    let key = |records: &[AttachmentRecord]| {
        let mut keys: Vec<_> = records
            .iter()
            .map(|r| (&r.attachment_id, &r.filename, r.version))
            .collect();
        keys.sort();
        keys.into_iter()
            .map(|(id, file, v)| (id.clone(), file.clone(), v))
            .collect::<Vec<_>>()
    };
    key(before) == key(after)
}

// A mark well in the future came from a clock since set back (ADR-0021#d81)
pub(super) fn trusted_mark(value: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let mark = chrono::DateTime::parse_from_rfc3339(value)
        .ok()?
        .with_timezone(&chrono::Utc);
    let drift = chrono::Duration::minutes(i64::from(CHECK_OVERLAP_MINUTES));
    (mark <= chrono::Utc::now() + drift).then_some(mark)
}

pub(super) fn minutes_since(mark: chrono::DateTime<chrono::Utc>) -> u64 {
    let seconds = (chrono::Utc::now() - mark).num_seconds();
    u64::try_from(seconds).unwrap_or(0).div_ceil(60)
}

pub(super) fn restore_extras(
    state: &StateDb,
    page_id: &str,
    extras: &crate::pagestore::PageExtras,
) -> Result<()> {
    if state.page_attachments(page_id)?.is_empty() {
        let attachments: Vec<confed_api::Attachment> =
            serde_json::from_str(&extras.attachments).unwrap_or_default();
        for attachment in attachments {
            state.upsert_attachment(&AttachmentRecord {
                attachment_id: attachment.id.0.clone(),
                page_id: page_id.to_string(),
                filename: attachment.filename.clone(),
                media_type: attachment.media_type.clone(),
                file_size: attachment.file_size,
                version: attachment.version,
                sha256: None,
                downloaded: false,
            })?;
        }
    }

    if state.page_comments(page_id)?.is_empty() {
        let comments: Vec<Comment> = serde_json::from_str(&extras.comments).unwrap_or_default();
        for comment in comments {
            state.upsert_comment(&comment_record(page_id, &comment))?;
        }
    }
    Ok(())
}

fn record_summary(
    state: &StateDb,
    cache: Option<&PageStore>,
    summary: &PageSummary,
    checks: &mut [ExtraCheck],
    outcome: &mut FetchOutcome,
) -> Result<()> {
    let existing = state.get_remote(&summary.id.0)?;
    let have_current_body = existing
        .as_ref()
        .is_some_and(|r| r.version == summary.version && r.storage_body.is_some());

    let cached_body = if have_current_body {
        None
    } else {
        cache
            .as_ref()
            .and_then(|c| c.body(&summary.id.0, summary.version).ok().flatten())
    };
    let needs_body = !have_current_body && cached_body.is_none();

    state.upsert_remote(&RemotePage {
        page_id: summary.id.0.clone(),
        title: summary.title.clone(),
        parent_id: summary.parent_id.as_ref().map(|p| p.0.clone()),
        position: summary.position,
        version: summary.version,
        status: summary.status.as_str().to_string(),
        // Cloud lists no labels; the stored ones stay (SPEC-0002#s29)
        labels: summary
            .labels
            .clone()
            .or_else(|| existing.as_ref().map(|r| r.labels.clone()))
            .unwrap_or_default(),
        author: summary.author.clone(),
        created_at: summary.created_at.clone(),
        updated_at: summary.updated_at.clone(),
        storage_hash: cached_body.as_deref().map(hash_str),
        storage_body: cached_body.clone(),
        fetched_at: now(),
        deleted: false,
    })?;

    if needs_body {
        state.enqueue_fetch(&summary.id.0, &["body", "attachments", "comments"])?;
        return Ok(());
    }

    let voucher = if cached_body.is_some() {
        outcome.from_cache += 1;
        let extras = cache
            .as_ref()
            .and_then(|c| c.extras(&summary.id.0, summary.version).ok().flatten());
        match extras {
            Some(extras) => {
                let own_attachments = !state.page_attachments(&summary.id.0)?.is_empty();
                let own_comments = !state.page_comments(&summary.id.0)?.is_empty();
                restore_extras(state, &summary.id.0, &extras)?;
                Voucher::Cache {
                    own_attachments,
                    own_comments,
                }
            }
            None => Voucher::Nobody,
        }
    } else if existing.as_ref().is_some_and(|r| r.deleted) {
        // The search for changes missed this page while it was gone (ADR-0021#d81)
        Voucher::Nobody
    } else {
        Voucher::State
    };
    for check in checks {
        check.place(&summary.id.0, &voucher);
    }
    outcome.unchanged += 1;
    Ok(())
}

fn drop_vanished(
    state: &StateDb,
    live: &HashSet<String>,
    outcome: &mut FetchOutcome,
) -> Result<()> {
    for remote in state.remote_index()? {
        if !remote.deleted && !live.contains(&remote.page_id) {
            state.mark_remote_deleted(&remote.page_id)?;
            outcome.deleted_on_remote.push(remote.page_id);
        }
    }
    // Work owed for a page that is gone would fail on every fetch (ADR-0021#d80)
    for (id, _) in state.pending_fetches()? {
        if !live.contains(&id) {
            state.mark_fetch_done(&id)?;
        }
    }
    Ok(())
}

impl SyncEngine {
    /// Refreshes the workspace's view of the server: the listing, bodies of changed pages,
    /// attachments and comments. Working files are untouched.
    ///
    /// # Errors
    ///
    /// The space cannot be listed, the state database cannot be read or written, or (exit 7)
    /// the server says most of the space is gone. A single page that cannot be read is listed
    /// in [`FetchOutcome::failed`] instead.
    pub async fn fetch(&self, ws: &mut Workspace, opts: &FetchOptions) -> Result<FetchOutcome> {
        Ok(self.fetch_tracking(ws, opts).await?.0)
    }

    async fn scoped_ids(
        &self,
        scope: &crate::workspace::Scope,
        summaries: &[PageSummary],
    ) -> Result<HashSet<String>> {
        let mut keep: HashSet<String> = summaries.iter().map(|s| s.id.0.clone()).collect();
        if let Some(root) = &scope.root {
            let mut children: HashMap<String, Vec<String>> = HashMap::new();
            // Pages in a folder count as under whatever holds the folder (SPEC-0002#s35)
            let mut containers: Vec<(String, String)> = Vec::new();
            for s in summaries {
                let parent = match (&s.parent_id, &s.container_id) {
                    (Some(parent), _) => Some(parent.0.clone()),
                    (None, Some(container)) => {
                        let kind = s.container_parent.clone().unwrap_or_default();
                        containers.push((kind, container.clone()));
                        Some(format!("container:{container}"))
                    }
                    (None, None) => None,
                };
                if let Some(parent) = parent {
                    children.entry(parent).or_default().push(s.id.0.clone());
                }
            }
            let mut asked = HashSet::new();
            while let Some((kind, container)) = containers.pop() {
                if !asked.insert(container.clone()) {
                    continue;
                }
                let node = format!("container:{container}");
                match self.client.container_parent(&kind, &container).await {
                    Ok(Some((parent_kind, parent))) if parent_kind == "page" => {
                        children.entry(parent).or_default().push(node);
                    }
                    Ok(Some((parent_kind, parent))) => {
                        children
                            .entry(format!("container:{parent}"))
                            .or_default()
                            .push(node);
                        containers.push((parent_kind, parent));
                    }
                    Ok(None) => {}
                    Err(e) => tracing::warn!(
                        target: "confed::sync",
                        container = %container, error = %e.full_message(),
                        "could not tell what a folder sits under; its pages are left out"
                    ),
                }
            }
            let mut subtree = HashSet::new();
            let mut stack = vec![root.clone()];
            while let Some(id) = stack.pop() {
                if subtree.insert(id.clone()) {
                    stack.extend(children.get(&id).into_iter().flatten().cloned());
                }
            }
            keep.retain(|id| subtree.contains(id));
        }
        if let Some(label) = &scope.label {
            let cql = format!(
                "space = \"{}\" and type = page and label = \"{}\"",
                self.space.key,
                label.replace('"', "\\\"")
            );
            let labelled: HashSet<String> = self
                .client
                .search_cql(&cql, 100_000)
                .await?
                .into_iter()
                .map(|r| r.page_id.0)
                .collect();
            keep.retain(|id| labelled.contains(id));
        }
        Ok(keep)
    }

    pub(super) async fn fetch_tracking(
        &self,
        ws: &mut Workspace,
        opts: &FetchOptions,
    ) -> Result<(FetchOutcome, ExtrasRead)> {
        let mut outcome = FetchOutcome::default();
        // Taken before anything is asked, so no change falls between two fetches (ADR-0021#d81)
        let started = now();
        // Losing the cache costs bandwidth, not correctness (ADR-0021#d80)
        let cache = ws.page_store().ok();
        let state = ws.state();

        let pending = state.pending_fetches()?;
        outcome.resumed = !pending.is_empty();

        // A page's version says nothing about these two, so each has a mark (SPEC-0002#s29)
        let mut checks = [
            ExtraCheck::new(Extra::Attachments, state, cache.as_ref())?,
            ExtraCheck::new(Extra::Comments, state, cache.as_ref())?,
        ];

        self.progress.stage("Listing pages", None);
        let mut summaries = self.client.list_pages(&self.space).await?;
        let authors: Vec<String> = summaries.iter().filter_map(|s| s.author.clone()).collect();
        self.name_authors(ws, authors).await?;
        for summary in &mut summaries {
            summary.author = author_name(ws, summary.author.take());
        }
        // A page placed beside one of these would land in its container (SPEC-0002#s35)
        let contained: Vec<&str> = summaries
            .iter()
            .filter(|s| s.container_parent.is_some())
            .map(|s| s.id.0.as_str())
            .collect();
        state.set_meta(CONTAINED_PAGES_KEY, &serde_json::to_string(&contained)?)?;
        let mut live: HashSet<String> = summaries.iter().map(|s| s.id.0.clone()).collect();
        let left_scope = self.leave_scope(ws, &mut summaries, &live).await?;
        outcome.under_containers = summaries
            .iter()
            .filter_map(|s| Some((s.title.clone(), s.container_parent.clone()?)))
            .collect();
        self.keep_unless_gone(state, &mut live, opts.allow_mass_delete)
            .await?;
        for id in &left_scope {
            live.remove(id);
        }

        // One write, so a fetch stopped halfway leaves the previous listing whole (ADR-0021#d85)
        state.atomically(|state| {
            for summary in &summaries {
                if opts.wants(summary) {
                    record_summary(state, cache.as_ref(), summary, &mut checks, &mut outcome)?;
                }
            }
            drop_vanished(state, &live, &mut outcome)
        })?;

        self.queue_rereads(state, opts, &mut checks).await?;
        // The queue outlives an interrupted run, so the marks can move now (ADR-0021#d81)
        for check in checks.iter().filter(|c| c.checked) {
            state.set_meta(check.extra.mark_key(), &started)?;
        }

        let work: Vec<FetchWork> = state
            .pending_fetches()?
            .into_iter()
            .map(|(page_id, needs)| FetchWork::owed(page_id, &needs))
            .collect();
        let titles: HashMap<String, String> = summaries
            .iter()
            .map(|s| (s.id.0.clone(), s.title.clone()))
            .collect();
        self.progress.stage("Fetching", Some(work.len()));
        let tally = self.run_fetches(ws, work, &titles).await?;
        // A label changes without a new version, so the listing misses it (SPEC-0002#s29)
        if !opts.pages.is_empty() && !tally.interrupted {
            for error in self.refresh_labels(ws, &opts.pages).await? {
                outcome.failed.push(FailedPage {
                    page_id: String::new(),
                    title: String::new(),
                    error,
                    path: String::new(),
                });
            }
        }
        outcome.fetched = tally.fetched;
        outcome.attachments_refreshed = tally.attachments_refreshed;
        outcome.attachments_changed = tally.attachments_changed;
        outcome.comments_refreshed = tally.comments_refreshed;
        outcome.comments_changed = tally.comments_changed;
        outcome.failed.extend(tally.failed);

        // Not while anything is owed: the cache's copies may be older (ADR-0021#d81)
        if ws.state().pending_fetches()?.is_empty() {
            if let Ok(cache) = ws.page_store() {
                for check in checks.iter().filter(|c| c.checked) {
                    match check.extra {
                        Extra::Attachments => cache.set_attachments_checked_at(&started)?,
                        Extra::Comments => cache.set_comments_checked_at(&started)?,
                    }
                }
            }
        }
        let [attachments, comments] = checks;
        outcome.attachment_check_failed = attachments.failed;
        outcome.comment_check_failed = comments.failed;
        if tally.interrupted {
            outcome.interrupted = true;
            self.progress.finish();
            return Ok((outcome, tally.read));
        }

        self.resolve_mentioned_users(ws).await?;
        ws.state().set_meta("last_fetch_at", &now())?;
        self.progress.finish();
        Ok((outcome, tally.read))
    }

    // The rest of the listing is neither stored nor taken for deleted (ADR-0021#d83)
    async fn leave_scope(
        &self,
        ws: &Workspace,
        summaries: &mut Vec<PageSummary>,
        live: &HashSet<String>,
    ) -> Result<Vec<String>> {
        let scope = ws.scope()?;
        if scope.is_whole_space() {
            return Ok(Vec::new());
        }
        let keep = self.scoped_ids(&scope, summaries).await?;
        summaries.retain(|s| keep.contains(&s.id.0));
        Ok(ws
            .state()
            .remote_index()?
            .into_iter()
            .filter(|r| !r.deleted && live.contains(&r.page_id) && !keep.contains(&r.page_id))
            .map(|r| r.page_id)
            .collect())
    }

    async fn keep_unless_gone(
        &self,
        state: &StateDb,
        live: &mut HashSet<String>,
        allow_mass_delete: bool,
    ) -> Result<()> {
        // A page missing from one listing may only have been skipped (SPEC-0002#s41)
        let vanished: Vec<String> = state
            .remote_index()?
            .into_iter()
            .filter(|r| !r.deleted && !live.contains(&r.page_id))
            .map(|r| r.page_id)
            .collect();
        let tracked = state.remote_index()?.iter().filter(|r| !r.deleted).count();
        let mut gone_ids = Vec::new();
        for page_id in vanished {
            let gone = match self
                .client
                .get_page(&PageId::new(&page_id), BodyFormat::Storage)
                .await
            {
                Ok(page) => {
                    matches!(
                        page.summary.status,
                        confed_api::PageStatus::Trashed
                            | confed_api::PageStatus::Deleted
                            | confed_api::PageStatus::Archived
                    ) || (!page.summary.space_key.is_empty()
                        && page.summary.space_key != self.space.key)
                }
                Err(confed_api::ApiError::NotFound(_)) => true,
                // Not known to be gone; the next fetch asks again (ADR-0021#d82)
                Err(e) => {
                    tracing::debug!(
                        target: "confed::sync",
                        page = %page_id, error = %e.full_message(),
                        "a page missing from the listing could not be looked up"
                    );
                    false
                }
            };
            if gone {
                gone_ids.push(page_id);
            } else {
                live.insert(page_id);
            }
        }

        // Most of a space gone is more likely another site or an outage (ADR-0021#d82)
        if !allow_mass_delete && gone_ids.len() >= MASS_DELETE_MIN && gone_ids.len() * 2 > tracked {
            return Err(ConfedError::refused(
                "mass_delete",
                crate::error::ExitCode::State,
                format!(
                    "the server says {} of the {tracked} pages of space {} are gone; nothing was \
                     marked deleted",
                    gone_ids.len(),
                    self.space.key
                ),
                Some(
                    "check the base URL and your permissions; if the pages really are gone, run \
                     again with --allow-mass-delete"
                        .into(),
                ),
            ));
        }
        Ok(())
    }

    async fn queue_rereads(
        &self,
        state: &StateDb,
        opts: &FetchOptions,
        checks: &mut [ExtraCheck],
    ) -> Result<()> {
        let whole_space = opts.pages.is_empty() && opts.since.is_none();
        let mut reread: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for check in checks {
            let extra = check.extra;
            let mut again: BTreeSet<&String> = check.uncovered.iter().collect();
            check.checked = whole_space;
            if !opts.pages.is_empty() {
                again.extend(&check.covered);
            } else if let (true, Some(mark)) =
                (whole_space && !check.covered.is_empty(), check.oldest_mark)
            {
                self.progress
                    .stage(&format!("Checking {}", extra.name()), None);
                let minutes = minutes_since(mark) + u64::from(CHECK_OVERLAP_MINUTES);
                let activity = match extra {
                    Extra::Attachments => {
                        self.client
                            .recent_attachment_activity(&self.space, minutes)
                            .await
                    }
                    Extra::Comments => {
                        self.client
                            .recent_comment_activity(&self.space, minutes)
                            .await
                    }
                };
                match activity {
                    Ok(confed_api::ContentActivity::Pages(pages)) => {
                        again.extend(
                            check
                                .covered
                                .iter()
                                .filter(|id| pages.iter().any(|p| p.0 == **id)),
                        );
                    }
                    Ok(confed_api::ContentActivity::Unbounded) => again.extend(&check.covered),
                    Err(e) => {
                        check.checked = false;
                        check.failed = Some(e.full_message());
                    }
                }
            }
            if !again.is_empty() && check.state_mark.is_none() && whole_space {
                tracing::info!(
                    target: "confed::sync",
                    pages = again.len(),
                    "reading every page's {} once: this workspace has not checked them before",
                    extra.name()
                );
            }
            for id in again {
                reread.entry(id.clone()).or_default().push(extra.name());
            }
        }
        let queued: HashMap<String, Vec<String>> = state.pending_fetches()?.into_iter().collect();
        for (id, mut needs) in reread {
            let owed = queued.get(&id).map(Vec::as_slice).unwrap_or_default();
            if owed.iter().any(|n| n == "body") {
                continue;
            }
            for need in owed {
                if !needs.contains(&need.as_str()) {
                    needs.push(need);
                }
            }
            state.enqueue_fetch(&id, &needs)?;
        }
        Ok(())
    }

    // Fetched concurrently, written by one writer, a page at a time (ADR-0021#d85)
    pub(super) async fn run_fetches(
        &self,
        ws: &mut Workspace,
        work: Vec<FetchWork>,
        titles: &HashMap<String, String>,
    ) -> Result<FetchTally> {
        let mut tally = FetchTally::default();
        let title_of = |id: &str| titles.get(id).cloned().unwrap_or_default();

        let mut inflight = FuturesUnordered::new();
        let mut work = work.into_iter();
        for _ in 0..self.concurrency {
            if let Some(item) = work.next() {
                inflight.push(self.fetch_one(item));
            }
        }
        while let Some(result) = inflight.next().await {
            if !crate::interrupt::requested() {
                if let Some(item) = work.next() {
                    inflight.push(self.fetch_one(item));
                }
            }
            match result {
                Ok((id, Fetched::Page(fetched))) => {
                    let title = &fetched.page.summary.title;
                    self.progress.item(title);
                    Self::store_fetched(ws, &id, &fetched)?;
                    tally.fetched += 1;
                    match &fetched.attachments {
                        Ok(_) => tally.read.attachments.push(id.clone()),
                        Err(error) => tally.failed.push(FailedPage {
                            page_id: id.clone(),
                            title: title.clone(),
                            error: format!(
                                "the page was fetched, but its attachments could not be listed \
                                 (the ones already here are kept): {error}"
                            ),
                            path: String::new(),
                        }),
                    }
                    match &fetched.comments {
                        Ok(_) => tally.read.comments.push(id),
                        Err(error) => tally.failed.push(FailedPage {
                            title: title.clone(),
                            error: format!(
                                "the page was fetched, but its comments could not be read \
                                 (the ones already here are kept): {error}"
                            ),
                            page_id: id,
                            path: String::new(),
                        }),
                    }
                }
                Ok((
                    id,
                    Fetched::Extras {
                        attachments,
                        comments,
                    },
                )) => {
                    let title = title_of(&id);
                    self.progress.item(&title);
                    Self::store_extras(ws, &id, &title, attachments, comments, &mut tally)?;
                }
                Err((item, e)) => {
                    let title = title_of(&item.page_id);
                    self.progress.item(&title);
                    tally.failed.push(FailedPage {
                        page_id: item.page_id,
                        title,
                        error: e.full_message(),
                        path: String::new(),
                    });
                }
            }
        }
        tally.interrupted = crate::interrupt::requested();
        tally.attachments_changed.sort();
        tally.comments_changed.sort();
        // On Cloud a new marker raises no version, and the base must take it in (SPEC-0002#s30)
        for id in &tally.comments_changed {
            if let Err(e) = self.adopt_server_markers(ws, id).await {
                tracing::warn!(
                    target: "confed::sync",
                    page = %id, error = %e.full_message(),
                    "could not check the page body for new comment markers"
                );
            }
        }
        Ok(tally)
    }

    fn store_extras(
        ws: &mut Workspace,
        id: &str,
        title: &str,
        attachments: Option<Listed<confed_api::Attachment>>,
        comments: Option<Listed<Comment>>,
        tally: &mut FetchTally,
    ) -> Result<()> {
        let began = ws.state().begin()?;
        let stored: Result<()> = (|| {
            let mut read: Vec<&str> = Vec::new();
            let mut failed = |error: String| {
                tally.failed.push(FailedPage {
                    page_id: id.to_string(),
                    title: title.to_string(),
                    error,
                    path: String::new(),
                });
            };
            match attachments {
                Some(Ok(listed)) => {
                    if Self::refresh_attachments(ws, id, &listed)? {
                        tally.attachments_changed.push(id.to_string());
                    }
                    tally.attachments_refreshed += 1;
                    tally.read.attachments.push(id.to_string());
                    read.push(Extra::Attachments.name());
                }
                Some(Err(e)) => {
                    failed(format!("its attachments could not be listed again: {e}"));
                }
                None => {}
            }
            match comments {
                Some(Ok(comments)) => {
                    if Self::store_comments(ws, id, &comments, true)? {
                        tally.comments_changed.push(id.to_string());
                    }
                    tally.comments_refreshed += 1;
                    tally.read.comments.push(id.to_string());
                    read.push(Extra::Comments.name());
                }
                Some(Err(e)) => {
                    failed(format!("its comments could not be read again: {e}"));
                }
                None => {}
            }
            // Whatever failed stays in the queue (ADR-0021#d80)
            ws.state().mark_fetched(id, &read)?;
            Ok(())
        })();
        ws.state().finish(began, stored.is_ok())?;
        stored
    }

    pub(super) async fn author_named(
        &self,
        ws: &Workspace,
        author: Option<String>,
    ) -> Result<Option<String>> {
        if let Some(id) = &author {
            self.name_authors(ws, vec![id.clone()]).await?;
        }
        Ok(author_name(ws, author))
    }

    pub(super) async fn named_record(
        &self,
        ws: &Workspace,
        page_id: &str,
        comment: &confed_api::Comment,
    ) -> Result<CommentRecord> {
        let mut record = comment_record(page_id, comment);
        record.author = self.author_named(ws, record.author.take()).await?;
        Ok(record)
    }

    // One that cannot be looked up keeps its id (SPEC-0002#s36)
    pub(super) async fn name_authors(&self, ws: &Workspace, ids: Vec<String>) -> Result<()> {
        if self.client.flavor() != confed_api::Flavor::Cloud {
            return Ok(());
        }
        let mut unknown: Vec<String> = Vec::new();
        for id in ids {
            if !id.is_empty() && !unknown.contains(&id) && ws.state().get_user(&id)?.is_none() {
                unknown.push(id);
            }
        }
        for id in unknown {
            let reference = confed_api::UserReference::AccountId(id.clone());
            if let Ok(user) = self.client.lookup_user(&reference).await {
                let profile_url = self.client.user_profile_url(&user);
                ws.state().upsert_user(&crate::state::UserRecord {
                    id,
                    id_attr: "account-id".into(),
                    username: user.username.clone(),
                    display_name: user.display_name,
                    profile_url,
                    fetched_at: now(),
                })?;
            }
        }
        Ok(())
    }

    // The only way a fetch learns of a changed label (SPEC-0002#s29)
    pub(super) async fn refresh_labels(
        &self,
        ws: &mut Workspace,
        ids: &[String],
    ) -> Result<Vec<String>> {
        let mut warnings = Vec::new();
        let mut reads =
            futures::stream::iter(ids.iter().map(|id| async move {
                (id.clone(), self.client.get_labels(&PageId::new(id)).await)
            }))
            .buffer_unordered(self.concurrency.max(1));
        while let Some((id, read)) = reads.next().await {
            match read {
                Ok(labels) => {
                    let Some(mut remote) = ws.state().get_remote(&id)? else {
                        continue;
                    };
                    if !worktree::same_labels(&remote.labels, &labels) {
                        remote.labels = labels;
                        ws.state().upsert_remote(&remote)?;
                    }
                }
                Err(e) => warnings.push(format!(
                    "page {id}: its labels could not be read again (the ones known are kept): \
                     {}",
                    ConfedError::from(e).full_message()
                )),
            }
        }
        Ok(warnings)
    }

    pub(super) async fn fetch_one(
        &self,
        item: FetchWork,
    ) -> std::result::Result<(String, Fetched), (FetchWork, ConfedError)> {
        let page_id = PageId::new(&item.page_id);
        let said = |e: confed_api::ApiError| ConfedError::from(e).full_message();
        let attachments = async { self.client.list_attachments(&page_id).await.map_err(said) };
        let comments = async { self.client.list_comments(&page_id).await.map_err(said) };

        if !item.body {
            let attachments = if item.attachments {
                Some(attachments.await)
            } else {
                None
            };
            let comments = if item.comments {
                Some(comments.await)
            } else {
                None
            };
            return Ok((
                item.page_id,
                Fetched::Extras {
                    attachments,
                    comments,
                },
            ));
        }
        match self.client.get_page(&page_id, BodyFormat::Storage).await {
            Ok(page) => {
                let fetched = FetchedPage {
                    page,
                    attachments: attachments.await,
                    comments: comments.await,
                };
                Ok((item.page_id, Fetched::Page(Box::new(fetched))))
            }
            Err(e) => Err((item, e.into())),
        }
    }

    // A body never lands without the lists read with it (ADR-0021#d85)
    pub(super) fn store_fetched(ws: &mut Workspace, id: &str, fetched: &FetchedPage) -> Result<()> {
        ws.atomically(|ws| Self::store_fetched_now(ws, id, fetched))
    }

    pub(super) fn store_fetched_now(
        ws: &mut Workspace,
        id: &str,
        fetched: &FetchedPage,
    ) -> Result<()> {
        let state = ws.state();
        let summary = &fetched.page.summary;
        state.upsert_remote(&RemotePage {
            page_id: id.to_string(),
            title: summary.title.clone(),
            parent_id: summary.parent_id.as_ref().map(|p| p.0.clone()),
            position: summary.position,
            version: summary.version,
            status: summary.status.as_str().to_string(),
            labels: match &summary.labels {
                Some(labels) => labels.clone(),
                None => state.get_remote(id)?.map(|r| r.labels).unwrap_or_default(),
            },
            author: author_name(ws, summary.author.clone()),
            created_at: summary.created_at.clone(),
            updated_at: summary.updated_at.clone(),
            storage_body: Some(fetched.page.body_storage.clone()),
            storage_hash: Some(hash_str(&fetched.page.body_storage)),
            fetched_at: now(),
            deleted: false,
        })?;
        if let Ok(cache) = ws.page_store() {
            cache.put_body(id, summary.version, &fetched.page.body_storage)?;
        }

        // A list that could not be read is still owed (ADR-0021#d80)
        let mut owed: Vec<&str> = Vec::new();
        match &fetched.attachments {
            Ok(attachments) => {
                Self::store_attachments(ws, id, attachments)?;
            }
            Err(_) => owed.push(Extra::Attachments.name()),
        }
        match &fetched.comments {
            Ok(comments) => {
                Self::store_comments(ws, id, comments, false)?;
            }
            Err(_) => owed.push(Extra::Comments.name()),
        }
        if owed.is_empty() {
            ws.state().mark_fetch_done(id)?;
        } else {
            ws.state().enqueue_fetch(id, &owed)?;
        }

        // A snapshot with a half missing would restore as "this page has none" (ADR-0021#d80)
        if let Ok(cache) = ws.page_store() {
            match (&fetched.attachments, &fetched.comments) {
                (Ok(attachments), Ok(comments)) => cache.put_extras(
                    id,
                    summary.version,
                    &crate::pagestore::PageExtras {
                        attachments: serde_json::to_string(attachments)?,
                        comments: serde_json::to_string(comments)?,
                    },
                )?,
                (Ok(attachments), Err(_)) => cache.put_attachments(
                    id,
                    summary.version,
                    &serde_json::to_string(attachments)?,
                )?,
                (Err(_), _) => {}
            }
        }
        Ok(())
    }

    // The hash of the copy confed wrote stays with the name (ADR-0021#d91)
    pub(super) fn store_attachments(
        ws: &mut Workspace,
        id: &str,
        listed: &[confed_api::Attachment],
    ) -> Result<bool> {
        let state = ws.state();
        let before = state.page_attachments(id)?;
        let mut after: Vec<AttachmentRecord> = Vec::with_capacity(listed.len());
        for attachment in listed {
            // The name becomes a path, so it must be one that can be (SPEC-0005#s17)
            if !attachments::is_storable(&attachment.filename) {
                tracing::warn!(
                    target: "confed::sync",
                    page = %id, attachment = %attachment.id, name = %attachment.filename,
                    "this attachment's name cannot be a file in the sidecar; it is left out"
                );
                continue;
            }
            // Two names one file cannot hold are not followed into storing two (SPEC-0005#s17)
            let same_file = |a: &AttachmentRecord| {
                a.filename == attachment.filename
                    || (!attachments::NAMES_ARE_CASE_SENSITIVE
                        && a.filename.to_lowercase() == attachment.filename.to_lowercase())
            };
            if after.iter().any(same_file) {
                if !after.iter().any(|a| a.filename == attachment.filename) {
                    tracing::warn!(
                        target: "confed::sync",
                        page = %id, name = %attachment.filename,
                        "another attachment of this page differs from this one only in case, \
                         which this system's files cannot tell apart; it is left out"
                    );
                }
                continue;
            }
            let same = before.iter().find(|b| b.attachment_id == attachment.id.0);
            // Deleted and attached again is a new attachment under an old name (ADR-0021#d91)
            let known = same.or_else(|| {
                before.iter().find(|b| {
                    b.filename == attachment.filename
                        && !listed.iter().any(|a| a.id.0 == b.attachment_id)
                })
            });
            let current = same.is_some_and(|k| {
                k.downloaded && k.version == attachment.version && k.filename == attachment.filename
            });
            after.push(AttachmentRecord {
                attachment_id: attachment.id.0.clone(),
                page_id: id.to_string(),
                filename: attachment.filename.clone(),
                media_type: attachment.media_type.clone(),
                file_size: attachment.file_size,
                version: attachment.version,
                sha256: known.and_then(|k| k.sha256.clone()),
                downloaded: current,
            });
        }

        // Half of this would lose which copies are confed's (ADR-0021#d91)
        state.atomically(|state| {
            state.clear_page_attachments(id)?;
            for record in &after {
                state.upsert_attachment(record)?;
                state.forget_removed_attachment(id, &record.filename)?;
            }
            // A name that cannot be a file here has no copy to remove (SPEC-0005#s17)
            for gone in before.iter().filter(|b| {
                attachments::is_storable(&b.filename)
                    && !after.iter().any(|a| a.filename == b.filename)
            }) {
                state.note_removed_attachment(id, &gone.filename, gone.sha256.as_deref())?;
            }
            Ok(())
        })?;
        Ok(!same_attachments(&before, &after))
    }

    pub(super) fn refresh_attachments(
        ws: &mut Workspace,
        id: &str,
        listed: &[confed_api::Attachment],
    ) -> Result<bool> {
        let changed = Self::store_attachments(ws, id, listed)?;
        if let (Ok(cache), Some(remote)) = (ws.page_store(), ws.state().get_remote(id)?) {
            cache.refresh_attachments(id, remote.version, &serde_json::to_string(listed)?)?;
        }
        Ok(changed)
    }

    // With the body unmoved, where confed placed each anchor still holds (ADR-0021#d93)
    pub(super) fn store_comments(
        ws: &mut Workspace,
        id: &str,
        comments: &[Comment],
        same_body: bool,
    ) -> Result<bool> {
        let state = ws.state();
        let before = state.page_comments(id)?;
        let mut after: Vec<CommentRecord> =
            comments.iter().map(|c| comment_record(id, c)).collect();
        if same_body {
            for record in &mut after {
                let kept = before
                    .iter()
                    .find(|b| b.comment_id == record.comment_id)
                    .filter(|b| marker_ref(b).is_some() && marker_ref(b) == marker_ref(record));
                if let Some(kept) = kept {
                    record.anchor = kept.anchor.clone();
                }
            }
        }
        // Cloud calls a comment open for a while after its marker is gone (SPEC-0002#s31)
        if let Some(stored) = state.get_page(id)?.map(|p| p.storage_body) {
            for record in &mut after {
                let Some(mut anchor) = record
                    .anchor
                    .as_deref()
                    .and_then(|a| serde_json::from_str::<confed_api::InlineAnchor>(a).ok())
                else {
                    continue;
                };
                let gone = super::inline_marks::marker_gone(Some(&stored), &anchor);
                if gone && !anchor.orphaned && record.kind == "inline" && !record.resolved {
                    anchor.orphaned = true;
                    record.anchor = serde_json::to_string(&anchor).ok();
                }
            }
        }

        // A half-written set would lose threads (ADR-0021#d85)
        state.atomically(|state| {
            state.clear_page_comments(id)?;
            for record in &after {
                state.upsert_comment(record)?;
            }
            Ok(())
        })?;

        if same_body {
            if let (Ok(cache), Some(remote)) = (ws.page_store(), ws.state().get_remote(id)?) {
                cache.put_comments(id, remote.version, &serde_json::to_string(comments)?)?;
            }
        }
        Ok(!same_comments(&before, &after))
    }

    /// Reads one page's comments from the server again and brings its `comments.md` and the
    /// marks in its body in line. Unsent drafts and resolve requests are kept. Returns whether
    /// the comments had changed.
    ///
    /// # Errors
    ///
    /// The page is not in this workspace, the server cannot list its comments, or the state
    /// database or a file cannot be written.
    pub async fn refresh_comments(&self, ws: &mut Workspace, page_id: &str) -> Result<bool> {
        let record = ws
            .state()
            .get_page(page_id)?
            .ok_or_else(|| ConfedError::NotFound(format!("no page {page_id} in this workspace")))?;
        let comments = self.client.list_comments(&PageId::new(page_id)).await?;
        Self::store_comments(ws, page_id, &comments, true)?;
        Self::write_comments_sidecar(ws, page_id, &record.title, &record.local_path, true)
    }

    // A mention that cannot be resolved keeps its markup, which loses nothing (ADR-0021#d90)
    pub(super) async fn resolve_mentioned_users(&self, ws: &mut Workspace) -> Result<()> {
        let mut wanted: Vec<(String, String)> = Vec::new();
        let remote = ws.state().all_remote()?;
        let ids: Vec<String> = remote.iter().map(|r| r.page_id.clone()).collect();
        let mut bodies: Vec<String> = remote.into_iter().filter_map(|r| r.storage_body).collect();
        let mut authors: Vec<String> = Vec::new();
        for page_id in &ids {
            for comment in ws.state().page_comments(page_id)? {
                authors.extend(comment.author);
                bodies.extend(comment.body_storage);
            }
        }
        self.name_authors(ws, authors).await?;
        for body in &bodies {
            for (attr, id) in confed_converter::user_references(body) {
                if !wanted.iter().any(|(_, existing)| existing == &id) {
                    wanted.push((attr, id));
                }
            }
        }

        let mut unknown = Vec::new();
        for (attr, id) in wanted {
            if ws.state().get_user(&id)?.is_none() {
                unknown.push((attr, id));
            }
        }
        if !unknown.is_empty() {
            self.progress
                .stage("Looking up mentioned people", Some(unknown.len()));
        }
        for (attr, id) in unknown {
            self.progress.item(&id);
            let reference = match attr.as_str() {
                "account-id" => confed_api::UserReference::AccountId(id.clone()),
                "username" => confed_api::UserReference::Username(id.clone()),
                _ => confed_api::UserReference::UserKey(id.clone()),
            };
            match self.client.lookup_user(&reference).await {
                Ok(user) => {
                    let profile_url = self.client.user_profile_url(&user);
                    ws.state().upsert_user(&crate::state::UserRecord {
                        id,
                        id_attr: attr,
                        username: user.username.clone(),
                        display_name: user.display_name,
                        profile_url,
                        fetched_at: now(),
                    })?;
                }
                Err(e) => tracing::debug!(
                    target: "confed::sync",
                    user = %id, error = %e.full_message(),
                    "could not resolve a mention; its block stays as Confluence markup"
                ),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_under_a_folder_are_named_in_a_warning() {
        let outcome = FetchOutcome {
            under_containers: vec![
                ("Notes".into(), "folder".into()),
                ("Plan".into(), "whiteboard".into()),
            ],
            ..Default::default()
        };
        let warnings = outcome.check_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("2 pages") && warnings[0].contains("folder or whiteboard"),
            "{warnings:?}"
        );
        assert!(warnings[0].contains("Notes, Plan"), "{warnings:?}");
    }
}
