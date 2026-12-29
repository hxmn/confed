//! The sync engine: `fetch`, `pull`, `push`.
//!
//! Invariants that hold across all three:
//!
//! 1. The base (`pages` in `.state.db`) only ever advances to a state the server
//!    confirmed — a fetch result or a push response, never a local edit.
//! 2. Working files are written atomically (temp file + rename).
//! 3. `pull` never clobbers local edits it cannot merge; `push` never uploads a
//!    page whose base version is stale or whose merge is unresolved.

use crate::progress::{self, ProgressRef};
use crate::worktree::PageStanding;
use confed_api::{ConfluenceClient, SpaceId};
use std::collections::BTreeMap;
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

/// Fetches, pulls and pushes one space through one client. Holds no workspace: each call takes
/// the one to work on.
pub struct SyncEngine {
    client: Arc<dyn ConfluenceClient>,
    space: SpaceId,
    concurrency: usize,
    progress: ProgressRef,
    notes: Mutex<Vec<String>>,
}

/// A scan's pages grouped by state name, for reporting.
#[must_use]
pub fn group_by_state(statuses: &[PageStanding]) -> BTreeMap<&'static str, Vec<&PageStanding>> {
    let mut out: BTreeMap<&'static str, Vec<&PageStanding>> = BTreeMap::new();
    for status in statuses {
        out.entry(status.state.as_str()).or_default().push(status);
    }
    out
}

impl SyncEngine {
    /// An engine for `space`. `concurrency` is how many requests run at once; 0 takes what the
    /// server is known to bear.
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
            notes: Mutex::default(),
        }
    }

    /// Reports progress to `progress`; without this, it is discarded.
    #[must_use]
    pub fn with_progress(mut self, progress: ProgressRef) -> Self {
        self.progress = progress;
        self
    }

    /// The client the engine talks to the server through.
    pub fn client(&self) -> &Arc<dyn ConfluenceClient> {
        &self.client
    }
}
