//! Core of confed: workspace state, the sync engine, and everything that decides
//! what to write where.
//!
//! The sync model mirrors git: `pages` in `.state.db` is the **base** a working file
//! came from, `remote_pages` is what `fetch` last saw, and the `.md` files are the
//! working tree. A page's status is the comparison of the three.

pub mod agent_docs;
pub mod attachments;
pub mod comments;
pub mod config;
pub mod crossmove;
pub mod error;
pub mod frontmatter;
pub mod instance;
pub mod interrupt;
pub mod local;
pub mod lock;
pub mod merge;
pub mod pagestore;
pub mod paths;
pub mod people;
pub mod progress;
pub mod reanchor;
pub mod resolve;
pub mod session;
pub mod slug;
pub mod state;
pub mod sync;
pub mod workspace;
pub mod worktree;

pub use error::{ConfedError, ExitCode, Result};
