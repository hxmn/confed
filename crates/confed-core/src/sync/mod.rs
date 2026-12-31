//! The sync engine: `fetch`, `pull`, `push`.
//!
//! Invariants that hold across all three:
//!
//! 1. The base (`pages` in `.state.db`) only ever advances to a state the server
//!    confirmed — a fetch result or a push response, never a local edit.
//! 2. Working files are written atomically (temp file + rename).
//! 3. `pull` never clobbers local edits it cannot merge; `push` never uploads a
//!    page whose base version is stale or whose merge is unresolved.

use crate::attachments;
use crate::comments;
use crate::error::{ConfedError, Result};
use crate::frontmatter::{AttachmentRef, Frontmatter, Managed, MarkdownFile};
use crate::interrupt::Interrupt;
use crate::merge::{self, RemoteLabel, ScalarMerge};
use crate::paths::{self, Placement};
use crate::progress::{self, ProgressRef};
use crate::state::{
    hash_str, now, AttachmentRecord, CommentRecord, PageRecord, RemotePage, SyncState,
};
use crate::workspace::Workspace;
use crate::worktree::{self, LocalFile, PageState, PageStatus};
use confed_api::{
    BodyFormat, Comment, CommentKind, ConfluenceClient, NewPage, Page, PageId, PageUpdate, SpaceId,
};
use confed_converter::{
    marks, BlockMap, ConvertOptions, InlineMark, Mark, MarkId, MarkIssue, PlacedMark,
};
use futures::stream::FuturesUnordered;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};

mod comment_push;
mod convert;
mod fetch;
mod files;
mod inline_marks;
mod pull;
mod push;
mod sidecar;

pub use comment_push::*;
pub use convert::*;
pub use fetch::*;
pub use files::*;
pub use inline_marks::*;
pub use pull::*;
pub use push::*;
use sidecar::{
    listed_attachments, missing_comment_attachments, needs_download, same_refs, would_download,
    write_attachment_refs, AttachmentSync,
};

/// Moves pages between a workspace and the server.
pub struct SyncEngine {
    client: Arc<dyn ConfluenceClient>,
    space: SpaceId,
    concurrency: usize,
    progress: ProgressRef,
    interrupt: Interrupt,
    /// What a run has to tell its caller from deep inside, such as a body
    /// regenerated whole; drained into the outcome's warnings.
    notes: Mutex<Vec<String>>,
}

/// Group a scan's pages by state, for reporting.
#[must_use]
pub fn group_by_state(statuses: &[PageStatus]) -> BTreeMap<&'static str, Vec<&PageStatus>> {
    let mut out: BTreeMap<&'static str, Vec<&PageStatus>> = BTreeMap::new();
    for status in statuses {
        out.entry(status.state.as_str()).or_default().push(status);
    }
    out
}

impl SyncEngine {
    /// An engine for one space that sends at most `concurrency` requests at a time.
    pub fn new(client: Arc<dyn ConfluenceClient>, space: SpaceId, concurrency: usize) -> Self {
        let concurrency = if concurrency == 0 {
            client.capabilities().max_request_concurrency
        } else {
            concurrency
        };
        Self {
            client,
            space,
            concurrency,
            progress: progress::none(),
            interrupt: Interrupt::of_process(),
            notes: Mutex::default(),
        }
    }

    /// Report what the engine is doing. Without this, progress is discarded.
    #[must_use]
    pub fn with_progress(mut self, progress: ProgressRef) -> Self {
        self.progress = progress;
        self
    }

    /// Stop on this request instead of on the process's.
    #[must_use]
    pub fn with_interrupt(mut self, interrupt: Interrupt) -> Self {
        self.interrupt = interrupt;
        self
    }

    /// The client it talks to the server with.
    pub fn client(&self) -> &Arc<dyn ConfluenceClient> {
        &self.client
    }
}

#[cfg(test)]
mod tests;
