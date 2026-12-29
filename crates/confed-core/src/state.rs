//! `.state.db` — the last state confed observed on the server.
//!
//! Two tables carry the sync model: `pages` is the **base** (the version a
//! working file was materialized from, and the merge base for 3-way merges) and
//! `remote_pages` is what `fetch` last saw (the "remote-tracking" copy). Base is
//! only ever advanced to a state the server confirmed.

use crate::error::{ConfedError, Result};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The database's file name, in the workspace root.
pub const STATE_DB_FILENAME: &str = ".state.db";
/// The schema this build reads and writes, kept in `meta`. A database with a higher one
/// is refused.
pub const SCHEMA_VERSION: u32 = 2;

const SCHEMA_V2: &str = r"
CREATE TABLE users (
  id            TEXT PRIMARY KEY,
  id_attr       TEXT NOT NULL,
  username      TEXT,
  display_name  TEXT NOT NULL,
  profile_url   TEXT NOT NULL,
  fetched_at    TEXT NOT NULL
);

ALTER TABLE pages ADD COLUMN render_key TEXT NOT NULL DEFAULT '';
";

// no schema version of its own, so an older confed still opens it (ADR-0021#d52)
const SCHEMA_ADDITIONS: &str = r"
-- Attachments the server no longer lists, whose local copies a pull has yet to
-- remove. `sha256` is the copy confed last wrote, so a file changed since is
-- not taken for it.
CREATE TABLE IF NOT EXISTS removed_attachments (
  page_id  TEXT NOT NULL,
  filename TEXT NOT NULL,
  sha256   TEXT,
  PRIMARY KEY (page_id, filename)
);
";

const SCHEMA_V1: &str = r"
CREATE TABLE meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE pages (
  page_id       TEXT PRIMARY KEY,
  title         TEXT NOT NULL,
  slug          TEXT NOT NULL,
  local_path    TEXT NOT NULL,
  parent_id     TEXT,
  position      INTEGER,
  version       INTEGER NOT NULL,
  status        TEXT NOT NULL,
  labels        TEXT NOT NULL DEFAULT '[]',
  author        TEXT,
  created_at    TEXT,
  updated_at    TEXT,
  storage_body  BLOB NOT NULL,
  storage_hash  TEXT NOT NULL,
  markdown_hash TEXT NOT NULL,
  block_map     TEXT,
  sync_state    TEXT NOT NULL DEFAULT 'clean',
  synced_at     TEXT NOT NULL
);
-- Deliberately not UNIQUE: while a pull is rewriting a set of pages, two of
-- them can transiently claim the same path (two pages swapping titles is the
-- clearest case). Uniqueness is enforced by the filesystem, not by this index.
CREATE INDEX pages_local_path ON pages(local_path);

CREATE TABLE remote_pages (
  page_id      TEXT PRIMARY KEY,
  title        TEXT NOT NULL,
  parent_id    TEXT,
  position     INTEGER,
  version      INTEGER NOT NULL,
  status       TEXT NOT NULL,
  labels       TEXT NOT NULL DEFAULT '[]',
  author       TEXT,
  created_at   TEXT,
  updated_at   TEXT,
  storage_body BLOB,
  storage_hash TEXT,
  fetched_at   TEXT NOT NULL,
  deleted      INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE attachments (
  attachment_id TEXT PRIMARY KEY,
  page_id       TEXT NOT NULL,
  filename      TEXT NOT NULL,
  media_type    TEXT,
  file_size     INTEGER,
  version       INTEGER NOT NULL,
  sha256        TEXT,
  downloaded    INTEGER NOT NULL DEFAULT 0,
  UNIQUE (page_id, filename)
);

CREATE TABLE comments (
  comment_id        TEXT PRIMARY KEY,
  page_id           TEXT NOT NULL,
  parent_comment_id TEXT,
  kind              TEXT NOT NULL,
  author            TEXT,
  created_at        TEXT,
  body_storage      BLOB,
  body_markdown     TEXT NOT NULL,
  resolved          INTEGER NOT NULL DEFAULT 0,
  anchor            TEXT,
  synced_at         TEXT
);
CREATE INDEX comments_page ON comments(page_id);

CREATE TABLE fetch_queue (
  page_id TEXT PRIMARY KEY,
  needs   TEXT NOT NULL,
  done    INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE sync_log (
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  ts           TEXT NOT NULL,
  op           TEXT NOT NULL,
  page_id      TEXT,
  from_version INTEGER,
  to_version   INTEGER,
  result       TEXT NOT NULL,
  detail       TEXT
);
";
const CONTEXT_SETTINGS: [&str; 3] = ["base_url", "flavor", "space_key"];

/// The base record for a page: what the working file was materialized from.
#[derive(Clone, Debug, PartialEq)]
pub struct PageRecord {
    /// The page's id on the server.
    pub page_id: String,
    /// Its title at the base version.
    pub title: String,
    /// The file's name without `.md`; not always the slug of `title`, since a user may
    /// choose it.
    pub slug: String,
    /// The file's path relative to the workspace root, such as
    /// `Handbook/Onboarding.md`.
    pub local_path: String,
    /// The parent page's id, `None` for a page with no parent.
    pub parent_id: Option<String>,
    /// The page's place among its siblings, when the server gives one.
    pub position: Option<i64>,
    /// The base version: what a push sends as the version it edited.
    pub version: u32,
    /// The server's status for the page: `current` for a live one.
    pub status: String,
    /// Its labels at the base version.
    pub labels: Vec<String>,
    /// Who the server names as the page's author.
    pub author: Option<String>,
    /// When the page was created, as an ISO 8601 timestamp.
    pub created_at: Option<String>,
    /// When the base version was written, as an ISO 8601 timestamp.
    pub updated_at: Option<String>,
    /// Storage-format body of the base version, uncompressed in memory.
    pub storage_body: String,
    /// [`hash_str`] of `storage_body`.
    pub storage_hash: String,
    /// Content hash of the file as the last sync wrote it. A file that hashes
    /// differently has local edits.
    pub markdown_hash: String,
    /// JSON map from storage blocks to Markdown blocks, for block-level pushes; `None`
    /// when none was made.
    pub block_map: Option<String>,
    /// Whether a merge conflict is waiting to be resolved in the file.
    pub sync_state: SyncState,
    /// When the base was last written, as an ISO 8601 timestamp.
    pub synced_at: String,
    /// Fingerprint of what the Markdown was rendered from besides the page: the
    /// converter's version and the people it mentions. When it no longer matches, pull
    /// renders the file again.
    pub render_key: String,
}

/// Whether the last pull of a page left a conflict in its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncState {
    /// No conflict waiting. Says nothing about local edits.
    Clean,
    /// The file has conflict markers from a merge.
    Conflicted,
}

impl SyncState {
    /// The word stored in the database: `clean` or `conflicted`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            SyncState::Clean => "clean",
            SyncState::Conflicted => "conflicted",
        }
    }
    fn parse(s: &str) -> Self {
        if s == "conflicted" {
            SyncState::Conflicted
        } else {
            SyncState::Clean
        }
    }
}

/// What `fetch` last saw on the server.
#[derive(Clone, Debug, PartialEq)]
pub struct RemotePage {
    /// The page's id on the server.
    pub page_id: String,
    /// Its current title.
    pub title: String,
    /// The parent's id, which may be one confed has not listed.
    pub parent_id: Option<String>,
    /// The page's place among its siblings, when the server gives one.
    pub position: Option<i64>,
    /// The server's current version.
    pub version: u32,
    /// The server's status for the page: `current` for a live one.
    pub status: String,
    /// Its current labels.
    pub labels: Vec<String>,
    /// Who the server names as the page's author.
    pub author: Option<String>,
    /// When the page was created, as an ISO 8601 timestamp.
    pub created_at: Option<String>,
    /// When this version was written, as an ISO 8601 timestamp.
    pub updated_at: Option<String>,
    /// Storage-format body, `None` until it has been downloaded.
    pub storage_body: Option<String>,
    /// [`hash_str`] of `storage_body`, `None` with it.
    pub storage_hash: Option<String>,
    /// When fetch last saw the page, as an ISO 8601 timestamp.
    pub fetched_at: String,
    /// Whether the page is gone from the server, or in its trash.
    pub deleted: bool,
}

/// An attachment of a page, as last listed, and the state of its local copy.
#[derive(Clone, Debug, PartialEq)]
pub struct AttachmentRecord {
    /// The attachment's id on the server.
    pub attachment_id: String,
    /// The page it belongs to.
    pub page_id: String,
    /// Its name, unique on the page.
    pub filename: String,
    /// Its MIME type, when the server gives one.
    pub media_type: Option<String>,
    /// Size in bytes of the server's version.
    pub file_size: Option<u64>,
    /// The server's version of the attachment, as last listed.
    pub version: u32,
    /// Hash of the local copy as confed last downloaded or uploaded it: what
    /// tells a file edited since from one that is merely out of date.
    pub sha256: Option<String>,
    /// Whether that copy is the server's current version.
    pub downloaded: bool,
}

/// An attachment that is gone from the server while its local copy may still
/// be in the sidecar.
#[derive(Clone, Debug, PartialEq)]
pub struct RemovedAttachment {
    /// The page it was on.
    pub page_id: String,
    /// Its name in the page's sidecar.
    pub filename: String,
    /// Hash of the copy confed last wrote, if it ever wrote one.
    pub sha256: Option<String>,
}

/// A comment as the server last had it.
#[derive(Clone, Debug, PartialEq)]
pub struct CommentRecord {
    /// The comment's id on the server.
    pub comment_id: String,
    /// The page it is on.
    pub page_id: String,
    /// The comment it answers, `None` for the start of a thread.
    pub parent_comment_id: Option<String>,
    /// `footer` or `inline`.
    pub kind: String,
    /// Who wrote it, as the server names them.
    pub author: Option<String>,
    /// When it was written, as an ISO 8601 timestamp.
    pub created_at: Option<String>,
    /// The text in storage format, when the server gave it.
    pub body_storage: Option<String>,
    /// The text as Markdown.
    pub body_markdown: String,
    /// Whether the thread is resolved.
    pub resolved: bool,
    /// JSON-encoded `InlineAnchor` for inline comments.
    pub anchor: Option<String>,
    /// When it was last read from the server, as an ISO 8601 timestamp.
    pub synced_at: Option<String>,
}

/// Somebody confed resolved once and does not need to look up again.
#[derive(Clone, Debug, PartialEq)]
pub struct UserRecord {
    /// The id as it appears in page markup.
    pub id: String,
    /// Which `ri:user` attribute carried it: `account-id`, `userkey` or `username`.
    pub id_attr: String,
    /// The login name, when the server gives one.
    pub username: Option<String>,
    /// The name a mention shows.
    pub display_name: String,
    /// Where a mention links to.
    pub profile_url: String,
    /// When the person was looked up, as an ISO 8601 timestamp.
    pub fetched_at: String,
}

/// One line of the audit log, as `confed log --local` shows it.
#[derive(Clone, Debug)]
pub struct SyncLogEntry {
    /// Rises with every entry.
    pub id: i64,
    /// When it happened, as an ISO 8601 timestamp.
    pub ts: String,
    /// What was done: `pull-merge`, `push-update`, `resolve`.
    pub op: String,
    /// The page it was done to, `None` for the workspace as a whole.
    pub page_id: Option<String>,
    /// The page's version before.
    pub from_version: Option<u32>,
    /// The page's version after.
    pub to_version: Option<u32>,
    /// How it went: `ok`, `merged`, or a word for what is wrong, such as `conflict`.
    pub result: String,
    /// More about it, when there is more to say.
    pub detail: Option<String>,
}

/// A base page without its body. See [`StateDb::page_index`].
#[derive(Clone, Debug, PartialEq)]
pub struct PageEntry {
    /// The page's id on the server.
    pub page_id: String,
    /// Its title at the base version.
    pub title: String,
    /// The file's path relative to the workspace root.
    pub local_path: String,
    /// The parent page's id, `None` for a page with no parent.
    pub parent_id: Option<String>,
    /// The base version.
    pub version: u32,
}

/// A remote page without its body. See [`StateDb::remote_index`].
#[derive(Clone, Debug, PartialEq)]
pub struct RemoteEntry {
    /// The page's id on the server.
    pub page_id: String,
    /// Its current title.
    pub title: String,
    /// The parent's id, which may be one confed has not listed.
    pub parent_id: Option<String>,
    /// The server's current version.
    pub version: u32,
    /// Whether the page is gone from the server, or in its trash.
    pub deleted: bool,
}

/// An open `.state.db`.
#[derive(Debug)]
pub struct StateDb {
    conn: Connection,
    path: PathBuf,
    index_generation: std::cell::Cell<u64>,
}

impl StateDb {
    /// Open an existing state DB, or fail with the "not initialized" error.
    ///
    /// # Errors
    ///
    /// Fails when there is no `.state.db` in `dir`, when a newer confed wrote it, or
    /// when it cannot be opened or migrated.
    pub fn open(dir: &Path) -> Result<Self> {
        let path = dir.join(STATE_DB_FILENAME);
        if !path.exists() {
            return Err(ConfedError::not_initialized());
        }
        let conn = Connection::open(&path)?;
        let db = Self::configure(conn, path)?;
        db.migrate()?;
        Ok(db)
    }

    /// Create the state DB, or open it if it already exists.
    ///
    /// # Errors
    ///
    /// Fails when the file cannot be created or made private, or when an existing one
    /// cannot be opened or migrated.
    pub fn create(dir: &Path) -> Result<Self> {
        let path = dir.join(STATE_DB_FILENAME);
        let conn = Connection::open(&path)?;
        // it holds page bodies and comments, so only its owner may read it (ADR-0021#d53)
        crate::session::restrict_permissions(&path)?;
        let db = Self::configure(conn, path)?;
        db.migrate()?;
        Ok(db)
    }

    /// A database that lives as long as the value, for tests.
    ///
    /// # Errors
    ///
    /// Fails when `SQLite` cannot create the schema.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Self::configure(conn, PathBuf::from(":memory:"))?;
        db.migrate()?;
        Ok(db)
    }

    fn configure(conn: Connection, path: PathBuf) -> Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "busy_timeout", 5_000)?;
        Ok(Self {
            conn,
            path,
            index_generation: std::cell::Cell::new(0),
        })
    }

    /// Where the database is; `:memory:` for one that has no file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The connection itself, for statements this type has no method for.
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Start a transaction that rolls back unless it is committed. It does not join an
    /// open one: use [`Self::atomically`] for that.
    ///
    /// # Errors
    ///
    /// Fails when a transaction is open already or the database is locked.
    pub fn transaction(&mut self) -> Result<Transaction<'_>> {
        Ok(self.conn.transaction()?)
    }

    /// Run `f` as one transaction: every write it makes lands, or none does.
    /// Inside another transaction it joins that one.
    ///
    /// # Errors
    ///
    /// Fails with the error of `f`, or when the transaction cannot be opened or
    /// committed.
    pub fn atomically<T>(&self, f: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        let began = self.begin()?;
        let result = f(self);
        self.finish(began, result.is_ok())?;
        result
    }

    /// Open a transaction unless one is open already, saying which. Pair it
    /// with [`Self::finish`]. [`Self::atomically`] does both; use this pair when the
    /// workspace itself is needed while the transaction is open.
    ///
    /// # Errors
    ///
    /// Fails when another process holds the write lock for longer than five seconds.
    pub fn begin(&self) -> Result<bool> {
        if !self.conn.is_autocommit() {
            return Ok(false);
        }
        // takes the write lock now, so a second confed waits instead of failing (SPEC-0005#s10)
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        Ok(true)
    }

    /// Commit what [`Self::begin`] opened when `ok`, roll it back otherwise.
    /// Does nothing when `began` is false: the outer transaction decides.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot commit or roll back.
    pub fn finish(&self, began: bool, ok: bool) -> Result<()> {
        if !began {
            return Ok(());
        }
        if ok {
            self.conn.execute_batch("COMMIT")?;
        } else {
            // what the undone writes said may have been read meanwhile (ADR-0021#d54)
            self.touch_index();
            self.conn.execute_batch("ROLLBACK")?;
        }
        Ok(())
    }

    fn migrate(&self) -> Result<()> {
        // a migration stopped halfway leaves the database as it was (ADR-0021#d55)
        self.atomically(|db| {
            let has_meta: bool = db.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'meta')",
                [],
                |r| r.get(0),
            )?;
            let current: u32 = if has_meta {
                db.get_meta("schema_version")?.and_then(|v| v.parse().ok()).unwrap_or(0)
            } else {
                0
            };

            if current > SCHEMA_VERSION {
                return Err(ConfedError::state_with_hint(
                    format!(
                        "this .state.db was written by a newer confed (schema {current}, this build supports {SCHEMA_VERSION})"
                    ),
                    "upgrade confed, or delete .state.db and re-run `confed init` + `confed fetch`",
                ));
            }
            if current == 0 {
                db.conn.execute_batch(SCHEMA_V1)?;
            }
            if current < 2 {
                db.conn.execute_batch(SCHEMA_V2)?;
            }
            if current != SCHEMA_VERSION {
                db.set_meta("schema_version", &SCHEMA_VERSION.to_string())?;
            }
            db.conn.execute_batch(SCHEMA_ADDITIONS)?;
            Ok(())
        })
    }

    /// Cheap corruption check, used by `confed doctor`.
    ///
    /// # Errors
    ///
    /// Fails when the check itself cannot run. Corruption is described in the text,
    /// which is `ok` when there is none.
    pub fn integrity_check(&self) -> Result<String> {
        Ok(self
            .conn
            .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?)
    }

    /// One setting or bookmark of the workspace, such as `space_key`.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn get_meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// Store one setting, replacing what was there.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        if CONTEXT_SETTINGS.contains(&key) {
            self.touch_index();
        }
        self.conn.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Remove one setting; nothing happens when it is not there.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn delete_meta(&self, key: &str) -> Result<()> {
        if CONTEXT_SETTINGS.contains(&key) {
            self.touch_index();
        }
        self.conn
            .execute("DELETE FROM meta WHERE key = ?1", params![key])?;
        Ok(())
    }

    /// Every setting, ordered by key.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn all_meta(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT key, value FROM meta ORDER BY key")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Store the base of a page, replacing the one it had.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written or the body cannot be compressed.
    pub fn upsert_page(&self, page: &PageRecord) -> Result<()> {
        let before: Option<(String, String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT title, local_path, parent_id FROM pages WHERE page_id = ?1",
                params![page.page_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let after = (
            page.title.clone(),
            page.local_path.clone(),
            page.parent_id.clone(),
        );
        if before.as_ref() != Some(&after) {
            self.touch_index();
        }
        upsert_page_on(&self.conn, page)
    }

    /// Changes whenever something a conversion context is built from may have changed:
    /// a page's title, path or parent, a remote page's title or deletion, the people
    /// cache, the workspace's server. While it stays the same, a context can be reused.
    pub fn index_generation(&self) -> u64 {
        self.index_generation.get()
    }

    fn touch_index(&self) {
        self.index_generation.set(self.index_generation.get() + 1);
    }

    /// The base of a page, `None` when the page was never synced.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read or the stored body is corrupt.
    pub fn get_page(&self, page_id: &str) -> Result<Option<PageRecord>> {
        Ok(self
            .conn
            .query_row(
                "SELECT page_id, title, slug, local_path, parent_id, position, version, status,
                        labels, author, created_at, updated_at, storage_body, storage_hash,
                        markdown_hash, block_map, sync_state, synced_at, render_key
                 FROM pages WHERE page_id = ?1",
                params![page_id],
                page_from_row,
            )
            .optional()?)
    }

    /// The base of the page whose file is at `local_path`, relative to the workspace
    /// root.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read or the stored body is corrupt.
    pub fn get_page_by_path(&self, local_path: &str) -> Result<Option<PageRecord>> {
        Ok(self
            .conn
            .query_row(
                "SELECT page_id, title, slug, local_path, parent_id, position, version, status,
                        labels, author, created_at, updated_at, storage_body, storage_hash,
                        markdown_hash, block_map, sync_state, synced_at, render_key
                 FROM pages WHERE local_path = ?1",
                params![local_path],
                page_from_row,
            )
            .optional()?)
    }

    /// The base of every page, ordered by path. Use [`Self::all_pages_meta`] or
    /// [`Self::page_index`] when the bodies are not needed: reading them is slow.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read or a stored body is corrupt.
    pub fn all_pages(&self) -> Result<Vec<PageRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT page_id, title, slug, local_path, parent_id, position, version, status,
                    labels, author, created_at, updated_at, storage_body, storage_hash,
                    markdown_hash, block_map, sync_state, synced_at, render_key
             FROM pages ORDER BY local_path",
        )?;
        let rows = stmt.query_map([], page_from_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// [`Self::all_pages`] without the bodies and block maps, which are left
    /// empty. For what compares hashes and versions only, such as `status`.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn all_pages_meta(&self) -> Result<Vec<PageRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT page_id, title, slug, local_path, parent_id, position, version, status,
                    labels, author, created_at, updated_at, X'', storage_hash,
                    markdown_hash, NULL, sync_state, synced_at, render_key
             FROM pages ORDER BY local_path",
        )?;
        let rows = stmt.query_map([], page_from_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// [`Self::all_remote`] without the bodies: one that is stored reads as `Some("")`,
    /// one still to be downloaded as `None`.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn all_remote_meta(&self) -> Result<Vec<RemotePage>> {
        let mut stmt = self.conn.prepare(
            "SELECT page_id, title, parent_id, position, version, status, labels, author,
                    created_at, updated_at,
                    CASE WHEN storage_body IS NULL THEN NULL ELSE X'' END,
                    storage_hash, fetched_at, deleted
             FROM remote_pages ORDER BY page_id",
        )?;
        let rows = stmt.query_map([], remote_from_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Every page's identity and place, without its body: for what needs the
    /// whole space but none of its content (links, titles, paths).
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn page_index(&self) -> Result<Vec<PageEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT page_id, title, local_path, parent_id, version FROM pages ORDER BY local_path",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(PageEntry {
                page_id: r.get(0)?,
                title: r.get(1)?,
                local_path: r.get(2)?,
                parent_id: r.get(3)?,
                version: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// [`Self::page_index`] for what fetch last saw.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn remote_index(&self) -> Result<Vec<RemoteEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT page_id, title, parent_id, version, deleted FROM remote_pages ORDER BY page_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(RemoteEntry {
                page_id: r.get(0)?,
                title: r.get(1)?,
                parent_id: r.get(2)?,
                version: r.get(3)?,
                deleted: r.get::<_, i32>(4)? != 0,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Forget the base of a page, with its attachments and comments.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn delete_page(&self, page_id: &str) -> Result<()> {
        self.touch_index();
        self.atomically(|db| {
            db.conn
                .execute("DELETE FROM pages WHERE page_id = ?1", params![page_id])?;
            db.conn.execute(
                "DELETE FROM attachments WHERE page_id = ?1",
                params![page_id],
            )?;
            db.conn.execute(
                "DELETE FROM removed_attachments WHERE page_id = ?1",
                params![page_id],
            )?;
            db.conn
                .execute("DELETE FROM comments WHERE page_id = ?1", params![page_id])?;
            Ok(())
        })
    }

    /// Mark a page as conflicted, or as resolved.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn set_sync_state(&self, page_id: &str, state: SyncState) -> Result<()> {
        self.conn.execute(
            "UPDATE pages SET sync_state = ?2 WHERE page_id = ?1",
            params![page_id, state.as_str()],
        )?;
        Ok(())
    }

    /// Store what the server has for a page. Without a body, one stored earlier is
    /// kept.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written or the body cannot be compressed.
    pub fn upsert_remote(&self, page: &RemotePage) -> Result<()> {
        let before: Option<(String, i32)> = self
            .conn
            .query_row(
                "SELECT title, deleted FROM remote_pages WHERE page_id = ?1",
                params![page.page_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if before != Some((page.title.clone(), i32::from(page.deleted))) {
            self.touch_index();
        }
        upsert_remote_on(&self.conn, page)
    }

    /// What fetch last saw of a page, `None` when it never did.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read or the stored body is corrupt.
    pub fn get_remote(&self, page_id: &str) -> Result<Option<RemotePage>> {
        Ok(self
            .conn
            .query_row(
                "SELECT page_id, title, parent_id, position, version, status, labels, author,
                        created_at, updated_at, storage_body, storage_hash, fetched_at, deleted
                 FROM remote_pages WHERE page_id = ?1",
                params![page_id],
                remote_from_row,
            )
            .optional()?)
    }

    /// What fetch last saw of every page, deleted ones included, ordered by id.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read or a stored body is corrupt.
    pub fn all_remote(&self) -> Result<Vec<RemotePage>> {
        let mut stmt = self.conn.prepare(
            "SELECT page_id, title, parent_id, position, version, status, labels, author,
                    created_at, updated_at, storage_body, storage_hash, fetched_at, deleted
             FROM remote_pages ORDER BY page_id",
        )?;
        let rows = stmt.query_map([], remote_from_row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Record that the page is gone from the server. What was last seen of it is kept.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn mark_remote_deleted(&self, page_id: &str) -> Result<()> {
        self.touch_index();
        self.conn.execute(
            "UPDATE remote_pages SET deleted = 1 WHERE page_id = ?1",
            params![page_id],
        )?;
        Ok(())
    }

    /// Forget what fetch saw of a page.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn delete_remote(&self, page_id: &str) -> Result<()> {
        self.touch_index();
        self.conn.execute(
            "DELETE FROM remote_pages WHERE page_id = ?1",
            params![page_id],
        )?;
        Ok(())
    }

    /// Store an attachment, replacing what was recorded under its id.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written, or when another attachment of the
    /// page has the name.
    pub fn upsert_attachment(&self, a: &AttachmentRecord) -> Result<()> {
        self.conn.execute(
            "INSERT INTO attachments
                (attachment_id, page_id, filename, media_type, file_size, version, sha256, downloaded)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(attachment_id) DO UPDATE SET
                page_id = excluded.page_id, filename = excluded.filename,
                media_type = excluded.media_type, file_size = excluded.file_size,
                version = excluded.version, sha256 = excluded.sha256,
                downloaded = excluded.downloaded",
            params![
                a.attachment_id,
                a.page_id,
                a.filename,
                a.media_type,
                a.file_size.map(u64::cast_signed),
                a.version,
                a.sha256,
                i32::from(a.downloaded),
            ],
        )?;
        Ok(())
    }

    /// The attachments of a page, ordered by name.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn page_attachments(&self, page_id: &str) -> Result<Vec<AttachmentRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT attachment_id, page_id, filename, media_type, file_size, version, sha256, downloaded
             FROM attachments WHERE page_id = ?1 ORDER BY filename",
        )?;
        let rows = stmt.query_map(params![page_id], |r| {
            Ok(AttachmentRecord {
                attachment_id: r.get(0)?,
                page_id: r.get(1)?,
                filename: r.get(2)?,
                media_type: r.get(3)?,
                file_size: r.get::<_, Option<i64>>(4)?.map(i64::cast_unsigned),
                version: r.get(5)?,
                sha256: r.get(6)?,
                downloaded: r.get::<_, i32>(7)? != 0,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Forget one attachment.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn delete_attachment(&self, attachment_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM attachments WHERE attachment_id = ?1",
            params![attachment_id],
        )?;
        Ok(())
    }

    /// Forget every attachment of a page.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn clear_page_attachments(&self, page_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM attachments WHERE page_id = ?1",
            params![page_id],
        )?;
        Ok(())
    }

    /// Remember that the server no longer has this attachment, so the next
    /// pull removes the copy in the sidecar and a push does not upload it back.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn note_removed_attachment(
        &self,
        page_id: &str,
        filename: &str,
        sha256: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO removed_attachments (page_id, filename, sha256) VALUES (?1, ?2, ?3)
             ON CONFLICT(page_id, filename) DO UPDATE SET sha256 = excluded.sha256",
            params![page_id, filename, sha256],
        )?;
        Ok(())
    }

    /// The attachments of a page whose removal is still to be dealt with, ordered by
    /// name.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn removed_attachments(&self, page_id: &str) -> Result<Vec<RemovedAttachment>> {
        let mut stmt = self.conn.prepare(
            "SELECT page_id, filename, sha256 FROM removed_attachments
             WHERE page_id = ?1 ORDER BY filename",
        )?;
        let rows = stmt.query_map(params![page_id], |r| {
            Ok(RemovedAttachment {
                page_id: r.get(0)?,
                filename: r.get(1)?,
                sha256: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Drop the note: the removal was dealt with, or the name is an attachment again.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn forget_removed_attachment(&self, page_id: &str, filename: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM removed_attachments WHERE page_id = ?1 AND filename = ?2",
            params![page_id, filename],
        )?;
        Ok(())
    }

    /// Store a comment, replacing what was recorded under its id.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written or the body cannot be compressed.
    pub fn upsert_comment(&self, c: &CommentRecord) -> Result<()> {
        self.conn.execute(
            "INSERT INTO comments
                (comment_id, page_id, parent_comment_id, kind, author, created_at,
                 body_storage, body_markdown, resolved, anchor, synced_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(comment_id) DO UPDATE SET
                page_id = excluded.page_id, parent_comment_id = excluded.parent_comment_id,
                kind = excluded.kind, author = excluded.author, created_at = excluded.created_at,
                body_storage = excluded.body_storage, body_markdown = excluded.body_markdown,
                resolved = excluded.resolved, anchor = excluded.anchor,
                synced_at = excluded.synced_at",
            params![
                c.comment_id,
                c.page_id,
                c.parent_comment_id,
                c.kind,
                c.author,
                c.created_at,
                c.body_storage.as_ref().map(|b| compress(b)).transpose()?,
                c.body_markdown,
                i32::from(c.resolved),
                c.anchor,
                c.synced_at,
            ],
        )?;
        Ok(())
    }

    /// The page a comment is on, `None` when the comment is not known.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn comment_page(&self, comment_id: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT page_id FROM comments WHERE comment_id = ?1",
                params![comment_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The comments of a page, oldest first.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn page_comments(&self, page_id: &str) -> Result<Vec<CommentRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT comment_id, page_id, parent_comment_id, kind, author, created_at,
                    body_storage, body_markdown, resolved, anchor, synced_at
             FROM comments WHERE page_id = ?1 ORDER BY created_at, comment_id",
        )?;
        let rows = stmt.query_map(params![page_id], |r| {
            let body: Option<Vec<u8>> = r.get(6)?;
            Ok(CommentRecord {
                comment_id: r.get(0)?,
                page_id: r.get(1)?,
                parent_comment_id: r.get(2)?,
                kind: r.get(3)?,
                author: r.get(4)?,
                created_at: r.get(5)?,
                body_storage: body.and_then(|b| decompress(&b).ok()),
                body_markdown: r.get(7)?,
                resolved: r.get::<_, i32>(8)? != 0,
                anchor: r.get(9)?,
                synced_at: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Forget one comment.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn delete_comment(&self, comment_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM comments WHERE comment_id = ?1",
            params![comment_id],
        )?;
        Ok(())
    }

    /// Forget every comment of a page.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn clear_page_comments(&self, page_id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM comments WHERE page_id = ?1", params![page_id])?;
        Ok(())
    }

    /// Remember a person so their mentions render without another lookup.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn upsert_user(&self, user: &UserRecord) -> Result<()> {
        self.touch_index();
        self.conn.execute(
            "INSERT INTO users (id, id_attr, username, display_name, profile_url, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
                id_attr = excluded.id_attr, username = excluded.username,
                display_name = excluded.display_name, profile_url = excluded.profile_url,
                fetched_at = excluded.fetched_at",
            params![
                user.id,
                user.id_attr,
                user.username,
                user.display_name,
                user.profile_url,
                user.fetched_at
            ],
        )?;
        Ok(())
    }

    /// Everybody confed has looked up.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn all_users(&self) -> Result<Vec<UserRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, id_attr, username, display_name, profile_url, fetched_at FROM users",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(UserRecord {
                id: r.get(0)?,
                id_attr: r.get(1)?,
                username: r.get(2)?,
                display_name: r.get(3)?,
                profile_url: r.get(4)?,
                fetched_at: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// The person with this id in page markup, `None` when nobody looked them up.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn get_user(&self, id: &str) -> Result<Option<UserRecord>> {
        Ok(self.all_users()?.into_iter().find(|u| u.id == id))
    }

    /// Ask for parts of a page (`body`, `attachments`, `comments`) to be downloaded,
    /// replacing what was asked for before. Entries survive an interrupted fetch.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn enqueue_fetch(&self, page_id: &str, needs: &[&str]) -> Result<()> {
        self.conn.execute(
            "INSERT INTO fetch_queue (page_id, needs, done) VALUES (?1, ?2, 0)
             ON CONFLICT(page_id) DO UPDATE SET needs = excluded.needs, done = 0",
            params![page_id, serde_json::to_string(needs)?],
        )?;
        Ok(())
    }

    /// Ask for more of a page without dropping what is already owed for it.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read or written.
    pub fn enqueue_fetch_also(&self, page_id: &str, needs: &[&str]) -> Result<()> {
        let owed = self.pending_fetch(page_id)?.unwrap_or_default();
        let mut all: Vec<&str> = owed.iter().map(String::as_str).collect();
        all.extend(needs.iter().filter(|n| !owed.iter().any(|o| o == *n)));
        self.enqueue_fetch(page_id, &all)
    }

    /// The pages still to be downloaded, each with the parts it needs, ordered by id.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn pending_fetches(&self) -> Result<Vec<(String, Vec<String>)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT page_id, needs FROM fetch_queue WHERE done = 0 ORDER BY page_id")?;
        let rows = stmt.query_map([], |r| {
            let needs: String = r.get(1)?;
            Ok((r.get::<_, String>(0)?, needs))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, needs) = row?;
            out.push((id, serde_json::from_str(&needs).unwrap_or_default()));
        }
        Ok(out)
    }

    /// Settle a page's entry: everything it asked for has been read.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn mark_fetch_done(&self, page_id: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE fetch_queue SET done = 1 WHERE page_id = ?1",
            params![page_id],
        )?;
        Ok(())
    }

    /// What is still owed for one page, if anything is.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn pending_fetch(&self, page_id: &str) -> Result<Option<Vec<String>>> {
        let needs: Option<String> = self
            .conn
            .query_row(
                "SELECT needs FROM fetch_queue WHERE page_id = ?1 AND done = 0",
                params![page_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(needs.map(|needs| serde_json::from_str(&needs).unwrap_or_default()))
    }

    /// Take the parts that were `read` (`attachments`, `comments`) off a page's entry,
    /// and settle it once nothing is left. An entry still waiting for the body stays
    /// whole.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read or written.
    pub fn mark_fetched(&self, page_id: &str, read: &[&str]) -> Result<()> {
        let Some(needs) = self.pending_fetch(page_id)? else {
            return Ok(());
        };
        if needs.iter().any(|n| n == "body") {
            return Ok(());
        }
        let left: Vec<&str> = needs
            .iter()
            .map(String::as_str)
            .filter(|n| !read.contains(n))
            .collect();
        if left.is_empty() {
            self.mark_fetch_done(page_id)
        } else {
            self.enqueue_fetch(page_id, &left)
        }
    }

    /// [`Self::mark_fetched`] for a page's comments.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read or written.
    pub fn mark_comments_fetched(&self, page_id: &str) -> Result<()> {
        self.mark_fetched(page_id, &["comments"])
    }

    /// Drop every entry, settled or not.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn clear_fetch_queue(&self) -> Result<()> {
        self.conn.execute("DELETE FROM fetch_queue", [])?;
        Ok(())
    }

    /// How many entries are settled, and how many there are in all.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn fetch_queue_len(&self) -> Result<(usize, usize)> {
        let count = |sql: &str| -> Result<usize> {
            let rows: i64 = self.conn.query_row(sql, [], |r| r.get(0))?;
            Ok(usize::try_from(rows).unwrap_or(usize::MAX))
        };
        let total = count("SELECT COUNT(*) FROM fetch_queue")?;
        let done = count("SELECT COUNT(*) FROM fetch_queue WHERE done = 1")?;
        Ok((done, total))
    }

    /// Add a line to the audit log, dated now. The parameters are the fields of
    /// [`SyncLogEntry`].
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn log(
        &self,
        op: &str,
        page_id: Option<&str>,
        from_version: Option<u32>,
        to_version: Option<u32>,
        result: &str,
        detail: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO sync_log (ts, op, page_id, from_version, to_version, result, detail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![now(), op, page_id, from_version, to_version, result, detail],
        )?;
        Ok(())
    }

    /// The last `limit` lines of the audit log, newest first, of one page when
    /// `page_id` is given.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn recent_log(&self, limit: usize, page_id: Option<&str>) -> Result<Vec<SyncLogEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, ts, op, page_id, from_version, to_version, result, detail
             FROM sync_log
             WHERE (?1 IS NULL OR page_id = ?1)
             ORDER BY id DESC LIMIT ?2",
        )?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = stmt.query_map(params![page_id, limit], |r| {
            Ok(SyncLogEntry {
                id: r.get(0)?,
                ts: r.get(1)?,
                op: r.get(2)?,
                page_id: r.get(3)?,
                from_version: r.get(4)?,
                to_version: r.get(5)?,
                result: r.get(6)?,
                detail: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
}

/// [`StateDb::upsert_page`] on a bare connection, for a transaction. It does not move
/// [`StateDb::index_generation`].
///
/// # Errors
///
/// Fails when the database cannot be written or the body cannot be compressed.
pub fn upsert_page_on(conn: &Connection, page: &PageRecord) -> Result<()> {
    conn.execute(
        "INSERT INTO pages
            (page_id, title, slug, local_path, parent_id, position, version, status, labels,
             author, created_at, updated_at, storage_body, storage_hash, markdown_hash,
             block_map, sync_state, synced_at, render_key)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)
         ON CONFLICT(page_id) DO UPDATE SET
            title = excluded.title, slug = excluded.slug, local_path = excluded.local_path,
            parent_id = excluded.parent_id, position = excluded.position,
            version = excluded.version, status = excluded.status, labels = excluded.labels,
            author = excluded.author, created_at = excluded.created_at,
            updated_at = excluded.updated_at, storage_body = excluded.storage_body,
            storage_hash = excluded.storage_hash, markdown_hash = excluded.markdown_hash,
            block_map = excluded.block_map, sync_state = excluded.sync_state,
            synced_at = excluded.synced_at, render_key = excluded.render_key",
        params![
            page.page_id,
            page.title,
            page.slug,
            page.local_path,
            page.parent_id,
            page.position,
            page.version,
            page.status,
            serde_json::to_string(&page.labels)?,
            page.author,
            page.created_at,
            page.updated_at,
            compress(&page.storage_body)?,
            page.storage_hash,
            page.markdown_hash,
            page.block_map,
            page.sync_state.as_str(),
            page.synced_at,
            page.render_key,
        ],
    )?;
    Ok(())
}

/// [`StateDb::upsert_remote`] on a bare connection, for a transaction. It does not move
/// [`StateDb::index_generation`].
///
/// # Errors
///
/// Fails when the database cannot be written or the body cannot be compressed.
pub fn upsert_remote_on(conn: &Connection, page: &RemotePage) -> Result<()> {
    conn.execute(
        "INSERT INTO remote_pages
            (page_id, title, parent_id, position, version, status, labels, author,
             created_at, updated_at, storage_body, storage_hash, fetched_at, deleted)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)
         ON CONFLICT(page_id) DO UPDATE SET
            title = excluded.title, parent_id = excluded.parent_id,
            position = excluded.position, version = excluded.version,
            status = excluded.status, labels = excluded.labels, author = excluded.author,
            created_at = excluded.created_at, updated_at = excluded.updated_at,
            storage_body = COALESCE(excluded.storage_body, remote_pages.storage_body),
            storage_hash = COALESCE(excluded.storage_hash, remote_pages.storage_hash),
            fetched_at = excluded.fetched_at, deleted = excluded.deleted",
        params![
            page.page_id,
            page.title,
            page.parent_id,
            page.position,
            page.version,
            page.status,
            serde_json::to_string(&page.labels)?,
            page.author,
            page.created_at,
            page.updated_at,
            page.storage_body
                .as_ref()
                .map(|b| compress(b))
                .transpose()?,
            page.storage_hash,
            page.fetched_at,
            i32::from(page.deleted),
        ],
    )?;
    Ok(())
}

fn page_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<PageRecord> {
    let labels: String = r.get(8)?;
    let body: Vec<u8> = r.get(12)?;
    Ok(PageRecord {
        page_id: r.get(0)?,
        title: r.get(1)?,
        slug: r.get(2)?,
        local_path: r.get(3)?,
        parent_id: r.get(4)?,
        position: r.get(5)?,
        version: r.get(6)?,
        status: r.get(7)?,
        labels: serde_json::from_str(&labels).unwrap_or_default(),
        author: r.get(9)?,
        created_at: r.get(10)?,
        updated_at: r.get(11)?,
        storage_body: decompress(&body).map_err(|e| corrupt_body(12, e))?,
        storage_hash: r.get(13)?,
        markdown_hash: r.get(14)?,
        block_map: r.get(15)?,
        sync_state: SyncState::parse(&r.get::<_, String>(16)?),
        synced_at: r.get(17)?,
        render_key: r.get(18)?,
    })
}

fn remote_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RemotePage> {
    let labels: String = r.get(6)?;
    let body: Option<Vec<u8>> = r.get(10)?;
    Ok(RemotePage {
        page_id: r.get(0)?,
        title: r.get(1)?,
        parent_id: r.get(2)?,
        position: r.get(3)?,
        version: r.get(4)?,
        status: r.get(5)?,
        labels: serde_json::from_str(&labels).unwrap_or_default(),
        author: r.get(7)?,
        created_at: r.get(8)?,
        updated_at: r.get(9)?,
        storage_body: body
            .map(|b| decompress(&b))
            .transpose()
            .map_err(|e| corrupt_body(10, e))?,
        storage_hash: r.get(11)?,
        fetched_at: r.get(12)?,
        deleted: r.get::<_, i32>(13)? != 0,
    })
}

// read as empty, the page would look emptied and a push would send that (ADR-0021#d56)
fn corrupt_body(column: usize, e: ConfedError) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Blob, Box::new(e))
}

fn compress(text: &str) -> Result<Vec<u8>> {
    zstd::encode_all(text.as_bytes(), 3).map_err(|e| ConfedError::io("compressing page body", e))
}

fn decompress(bytes: &[u8]) -> Result<String> {
    // the `*_meta` queries select `X''` in a body's place (ADR-0021#d56)
    if bytes.is_empty() {
        return Ok(String::new());
    }
    let raw = zstd::decode_all(bytes).map_err(|e| ConfedError::io("decompressing page body", e))?;
    String::from_utf8(raw).map_err(|e| ConfedError::Other(format!("stored body is not UTF-8: {e}")))
}

/// The current time as confed stores it: UTC, ISO 8601, to the second.
#[must_use]
pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The SHA-256 of a text as lowercase hex, the form every stored hash has.
#[must_use]
pub fn hash_str(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    hex(&h.finalize())
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_are_stored_as_lowercase_hex() {
        assert_eq!(
            hash_str("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(hex(&[0x00, 0x0f, 0xa0, 0xff]), "000fa0ff");
    }

    #[cfg(unix)]
    #[test]
    fn the_state_database_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        StateDb::create(dir.path()).unwrap();
        let mode = std::fs::metadata(dir.path().join(STATE_DB_FILENAME))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "{mode:o}");
        crate::pagestore::PageStore::open(dir.path()).unwrap();
        let mode = std::fs::metadata(dir.path().join(crate::pagestore::PAGES_DB_FILENAME))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "{mode:o}");
    }

    fn sample_page(id: &str) -> PageRecord {
        PageRecord {
            page_id: id.into(),
            title: "Onboarding".into(),
            slug: "Onboarding".into(),
            local_path: format!("Handbook/{id}.md"),
            parent_id: Some("100".into()),
            position: Some(2),
            version: 7,
            status: "current".into(),
            labels: vec!["hr".into(), "onboarding".into()],
            author: Some("jdoe".into()),
            created_at: Some("2025-11-02T09:14:00Z".into()),
            updated_at: Some("2026-08-01T16:40:00Z".into()),
            storage_body: "<p>hello</p>".into(),
            storage_hash: hash_str("<p>hello</p>"),
            markdown_hash: hash_str("hello"),
            block_map: Some("{\"blocks\":[]}".into()),
            sync_state: SyncState::Clean,
            synced_at: now(),
            render_key: String::new(),
        }
    }

    #[test]
    fn atomic_runs_commit_whole_or_not_at_all_and_nest() {
        let db = StateDb::open_in_memory().unwrap();
        let failed: Result<()> = db.atomically(|db| {
            db.upsert_page(&sample_page("1001"))?;
            db.set_meta("halfway", "yes")?;
            Err(ConfedError::Other("stopped".into()))
        });
        assert!(failed.is_err());
        assert!(db.get_page("1001").unwrap().is_none(), "rolled back");
        assert!(db.get_meta("halfway").unwrap().is_none(), "rolled back");
        assert!(db.conn().is_autocommit(), "no transaction left open");

        let outer: Result<()> = db.atomically(|db| {
            db.upsert_page(&sample_page("1002"))?;
            db.delete_page("1002")?;
            db.upsert_page(&sample_page("1003"))?;
            Err(ConfedError::Other("stopped".into()))
        });
        assert!(outer.is_err());
        assert!(
            db.get_page("1003").unwrap().is_none(),
            "the inner run did not commit"
        );

        db.atomically(|db| db.upsert_page(&sample_page("1004")))
            .unwrap();
        assert!(db.get_page("1004").unwrap().is_some());
        assert_eq!(db.page_index().unwrap()[0].page_id, "1004");
    }

    #[test]
    fn a_corrupt_stored_body_is_an_error_not_an_empty_page() {
        let db = StateDb::open_in_memory().unwrap();
        db.upsert_page(&sample_page("1001")).unwrap();
        db.conn()
            .execute(
                "UPDATE pages SET storage_body = X'00' WHERE page_id = '1001'",
                [],
            )
            .unwrap();
        assert!(db.get_page("1001").is_err());
        assert!(db.all_pages().is_err());
        assert_eq!(db.page_index().unwrap().len(), 1);
    }

    #[test]
    fn schema_is_created_and_reported() {
        let db = StateDb::open_in_memory().unwrap();
        assert_eq!(
            db.get_meta("schema_version").unwrap().as_deref(),
            Some(SCHEMA_VERSION.to_string().as_str())
        );
        assert_eq!(db.integrity_check().unwrap(), "ok");
    }

    #[test]
    fn pages_round_trip_including_compressed_bodies() {
        let db = StateDb::open_in_memory().unwrap();
        let page = sample_page("163842");
        db.upsert_page(&page).unwrap();
        assert_eq!(db.get_page("163842").unwrap().unwrap(), page);
        assert_eq!(
            db.get_page_by_path("Handbook/163842.md").unwrap().unwrap(),
            page
        );

        let mut updated = page;
        updated.version = 8;
        updated.storage_body = "<p>changed</p>".into();
        db.upsert_page(&updated).unwrap();
        assert_eq!(db.all_pages().unwrap().len(), 1);
        assert_eq!(
            db.get_page("163842").unwrap().unwrap().storage_body,
            "<p>changed</p>"
        );
    }

    #[test]
    fn deleting_a_page_takes_its_attachments_and_comments() {
        let db = StateDb::open_in_memory().unwrap();
        db.upsert_page(&sample_page("1")).unwrap();
        db.upsert_attachment(&AttachmentRecord {
            attachment_id: "att1".into(),
            page_id: "1".into(),
            filename: "d.png".into(),
            media_type: None,
            file_size: Some(10),
            version: 1,
            sha256: Some("abc".into()),
            downloaded: true,
        })
        .unwrap();
        db.upsert_comment(&CommentRecord {
            comment_id: "c1".into(),
            page_id: "1".into(),
            parent_comment_id: None,
            kind: "footer".into(),
            author: Some("Alice".into()),
            created_at: Some(now()),
            body_storage: Some("<p>note</p>".into()),
            body_markdown: "note".into(),
            resolved: false,
            anchor: None,
            synced_at: Some(now()),
        })
        .unwrap();

        db.note_removed_attachment("1", "old.png", Some("def"))
            .unwrap();

        db.delete_page("1").unwrap();
        assert_eq!(
            db.page_attachments("1").unwrap(),
            [] as [AttachmentRecord; 0]
        );
        assert_eq!(
            db.removed_attachments("1").unwrap(),
            [] as [RemovedAttachment; 0]
        );
        assert_eq!(db.page_comments("1").unwrap(), [] as [CommentRecord; 0]);
    }

    #[test]
    fn a_removed_attachment_is_remembered_until_it_is_dealt_with() {
        let db = StateDb::open_in_memory().unwrap();
        db.note_removed_attachment("1", "old.png", Some("abc"))
            .unwrap();
        db.note_removed_attachment("1", "never-downloaded.png", None)
            .unwrap();
        db.note_removed_attachment("2", "other.png", None).unwrap();
        db.note_removed_attachment("1", "old.png", Some("def"))
            .unwrap();

        let removed = db.removed_attachments("1").unwrap();
        let names: Vec<&str> = removed.iter().map(|r| r.filename.as_str()).collect();
        assert_eq!(names, ["never-downloaded.png", "old.png"]);
        assert_eq!(removed[1].sha256.as_deref(), Some("def"));

        db.forget_removed_attachment("1", "old.png").unwrap();
        assert_eq!(db.removed_attachments("1").unwrap().len(), 1);
        assert_eq!(
            db.removed_attachments("2").unwrap().len(),
            1,
            "another page's is untouched"
        );
    }

    #[test]
    fn a_state_from_before_removals_were_tracked_gains_the_table_on_open() {
        let dir = tempfile::tempdir().unwrap();
        {
            let db = StateDb::create(dir.path()).unwrap();
            db.conn()
                .execute("DROP TABLE removed_attachments", [])
                .unwrap();
        }
        let db = StateDb::open(dir.path()).unwrap();
        assert_eq!(
            db.removed_attachments("1").unwrap(),
            [] as [RemovedAttachment; 0]
        );
        assert_eq!(
            db.get_meta("schema_version").unwrap().as_deref(),
            Some(SCHEMA_VERSION.to_string().as_str()),
            "an older confed can still open it"
        );
    }

    #[test]
    fn comment_bodies_survive_compression() {
        let db = StateDb::open_in_memory().unwrap();
        let comment = CommentRecord {
            comment_id: "c1".into(),
            page_id: "1".into(),
            parent_comment_id: Some("c0".into()),
            kind: "inline".into(),
            author: Some("Bob".into()),
            created_at: Some(now()),
            body_storage: Some("<p>Link the checklist?</p>".into()),
            body_markdown: "Link the checklist?".into(),
            resolved: true,
            anchor: Some(r#"{"text":"first week"}"#.into()),
            synced_at: Some(now()),
        };
        db.upsert_comment(&comment).unwrap();
        assert_eq!(db.page_comments("1").unwrap()[0], comment);
    }

    #[test]
    fn remote_upsert_keeps_a_body_when_only_metadata_is_refreshed() {
        let db = StateDb::open_in_memory().unwrap();
        let mut remote = RemotePage {
            page_id: "1".into(),
            title: "T".into(),
            parent_id: None,
            position: None,
            version: 3,
            status: "current".into(),
            labels: vec![],
            author: None,
            created_at: None,
            updated_at: None,
            storage_body: Some("<p>body</p>".into()),
            storage_hash: Some(hash_str("<p>body</p>")),
            fetched_at: now(),
            deleted: false,
        };
        db.upsert_remote(&remote).unwrap();

        remote.storage_body = None;
        remote.storage_hash = None;
        remote.version = 4;
        db.upsert_remote(&remote).unwrap();

        let stored = db.get_remote("1").unwrap().unwrap();
        assert_eq!(stored.version, 4);
        assert_eq!(stored.storage_body.as_deref(), Some("<p>body</p>"));
    }

    #[test]
    fn fetch_queue_tracks_progress_for_resume() {
        let db = StateDb::open_in_memory().unwrap();
        db.enqueue_fetch("1", &["body", "comments"]).unwrap();
        db.enqueue_fetch("2", &["body"]).unwrap();
        assert_eq!(db.pending_fetches().unwrap().len(), 2);

        db.mark_fetch_done("1").unwrap();
        let pending = db.pending_fetches().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].0, "2");
        assert_eq!(db.fetch_queue_len().unwrap(), (1, 2));

        db.enqueue_fetch("1", &["body"]).unwrap();
        assert_eq!(db.pending_fetches().unwrap().len(), 2);

        db.enqueue_fetch("3", &["comments"]).unwrap();
        db.mark_comments_fetched("1").unwrap();
        db.mark_comments_fetched("3").unwrap();
        let pending: Vec<String> = db
            .pending_fetches()
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(pending, ["1", "2"], "the body of page 1 is still owed");

        db.enqueue_fetch("4", &["attachments", "comments"]).unwrap();
        db.mark_fetched("4", &["attachments"]).unwrap();
        assert_eq!(
            db.pending_fetch("4").unwrap(),
            Some(vec!["comments".to_string()])
        );
        db.mark_fetched("4", &["comments"]).unwrap();
        assert_eq!(db.pending_fetch("4").unwrap(), None);
        db.mark_fetched("1", &["attachments", "comments"]).unwrap();
        assert_eq!(
            db.pending_fetch("1").unwrap(),
            Some(vec!["body".to_string()])
        );
        db.mark_fetched("nobody", &["comments"]).unwrap();

        db.enqueue_fetch("5", &["comments"]).unwrap();
        db.enqueue_fetch_also("5", &["attachments", "comments"])
            .unwrap();
        db.enqueue_fetch_also("6", &["attachments"]).unwrap();
        db.enqueue_fetch_also("1", &["attachments"]).unwrap();
        let needs = |id: &str| db.pending_fetch(id).unwrap().unwrap();
        assert_eq!(needs("5"), ["comments", "attachments"]);
        assert_eq!(needs("6"), ["attachments"]);
        assert_eq!(needs("1"), ["body", "attachments"]);
    }

    #[test]
    fn sync_log_returns_newest_first() {
        let db = StateDb::open_in_memory().unwrap();
        db.log("pull", Some("1"), Some(1), Some(2), "ok", None)
            .unwrap();
        db.log("push", Some("1"), Some(2), Some(3), "ok", Some("body"))
            .unwrap();
        let entries = db.recent_log(10, Some("1")).unwrap();
        assert_eq!(entries[0].op, "push");
        assert_eq!(entries[1].op, "pull");
        assert!(db.recent_log(10, Some("nope")).unwrap().is_empty());
    }

    #[test]
    fn conflicted_pages_are_remembered_across_opens() {
        let dir = tempfile::tempdir().unwrap();
        {
            let db = StateDb::create(dir.path()).unwrap();
            db.upsert_page(&sample_page("1")).unwrap();
            db.set_sync_state("1", SyncState::Conflicted).unwrap();
        }
        let db = StateDb::open(dir.path()).unwrap();
        assert_eq!(
            db.get_page("1").unwrap().unwrap().sync_state,
            SyncState::Conflicted
        );
    }

    #[test]
    fn opening_a_missing_workspace_says_how_to_fix_it() {
        let dir = tempfile::tempdir().unwrap();
        let err = StateDb::open(dir.path()).unwrap_err();
        assert_eq!(err.exit_code(), crate::error::ExitCode::State);
        assert!(err.hint().unwrap().contains("confed init"));
    }

    #[test]
    fn a_newer_schema_is_refused_rather_than_corrupted() {
        let dir = tempfile::tempdir().unwrap();
        {
            let db = StateDb::create(dir.path()).unwrap();
            db.set_meta("schema_version", "99").unwrap();
        }
        let err = StateDb::open(dir.path()).unwrap_err();
        assert!(err.to_string().contains("newer confed"));
    }

    #[test]
    fn a_failed_migration_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        {
            let conn = Connection::open(dir.path().join(STATE_DB_FILENAME)).unwrap();
            conn.execute_batch(SCHEMA_V1).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', '1')",
                [],
            )
            .unwrap();
            conn.execute_batch("ALTER TABLE pages ADD COLUMN render_key TEXT")
                .unwrap();
        }
        assert!(StateDb::open(dir.path()).is_err());

        let conn = Connection::open(dir.path().join(STATE_DB_FILENAME)).unwrap();
        let version: String = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(version, "1");
        let users: bool = conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'users')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            !users,
            "the step that worked was rolled back with the one that did not"
        );
    }

    #[test]
    fn a_v1_database_gains_the_v2_tables_without_losing_pages() {
        let dir = tempfile::tempdir().unwrap();
        {
            let conn = Connection::open(dir.path().join(STATE_DB_FILENAME)).unwrap();
            conn.execute_batch(SCHEMA_V1).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', '1')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO pages (page_id, title, slug, local_path, version, status,
                                    storage_body, storage_hash, markdown_hash, synced_at)
                 VALUES ('1', 'Kept', 'Kept', 'Kept.md', 3, 'current', ?1, 'h', 'h', '2026-01-01T00:00:00Z')",
                params![compress("<p>Kept.</p>").unwrap()],
            )
            .unwrap();
        }

        let db = StateDb::open(dir.path()).unwrap();
        assert_eq!(
            db.get_meta("schema_version").unwrap().as_deref(),
            Some(SCHEMA_VERSION.to_string().as_str())
        );

        let page = db
            .get_page("1")
            .unwrap()
            .expect("the page survived the migration");
        assert_eq!(page.title, "Kept");
        assert_eq!(page.version, 3);
        assert_eq!(
            page.render_key, "",
            "an unknown fingerprint means 'render it again'"
        );
        assert_eq!(page.storage_body, "<p>Kept.</p>");

        db.upsert_user(&UserRecord {
            id: "key-1".into(),
            id_attr: "userkey".into(),
            username: Some("alice.ng".into()),
            display_name: "Alice Ng".into(),
            profile_url: "https://wiki/display/~alice.ng".into(),
            fetched_at: now(),
        })
        .unwrap();
        assert_eq!(
            db.get_user("key-1").unwrap().unwrap().display_name,
            "Alice Ng"
        );
    }

    #[test]
    fn migrating_twice_is_harmless() {
        let dir = tempfile::tempdir().unwrap();
        StateDb::create(dir.path()).unwrap();
        let db = StateDb::open(dir.path()).unwrap();
        assert_eq!(db.integrity_check().unwrap(), "ok");
    }
}
