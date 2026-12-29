# ADR-0014: Architecture Overview

Status: design of record — where the implementation differs, the user documentation in `docs/` and the code are what is current · Schema/design version: 1 · Date: 2026-08-16

`confed` is an offline-first Confluence editor: it mirrors a Confluence space into a
directory of Markdown files and moves changes between disk and server with a git-like
command model (`fetch` / `pull` / `push` / `diff` / `status`).

## 1. Crate layout (cargo workspace)

```
confed/
├── Cargo.toml                  # workspace
├── crates/
│   ├── confed/                 # the app: the `confed` binary, wiring only
│   ├── confed-cli/             # clap CLI, the commands, output (human/JSON), context
│   ├── confed-tui/             # interactive terminal views (ratatui)
│   ├── confed-core/            # domain model, state DBs, sync engine, config resolution
│   ├── confed-converter/       # storage-format (XHTML) ⇄ Markdown converter
│   ├── confed-api/             # ConfluenceClient trait, types, HTTP, REST v1 formats, mock
│   ├── confed-dc/              # Data Center client (REST v1 + inline-comment API)
│   └── confed-cloud/           # Cloud client (REST v2)
└── docs/
```

Why a workspace and not one crate:

- **Testability**: `confed-converter` is pure (no IO) and gets heavy snapshot testing;
  `confed-dc` and `confed-cloud` are tested against `wiremock` in isolation;
  `confed-core` is tested with the mock `ConfluenceClient` from `confed-api`. Clean
  crate boundaries enforce those seams.
- **Compile times**: the converter and the TUI are the two heavy dependency trees; they
  rebuild independently.
- **Dependency direction is one-way**:

  ```
  confed ──▶ confed-tui ──▶ confed-cli ──▶ confed-core ──▶ confed-converter
     │            │             │               └────────▶ confed-api
     │            └─▶ confed-core, confed-api   ├──▶ confed-converter
     └──────────▶ confed-cli    └──▶ confed-dc, confed-cloud ──▶ confed-api
  ```

  The engine (`confed-core`) knows only the `ConfluenceClient` trait; the CLI picks the
  concrete client. `confed-cli` does not depend on the TUI: the app hands it the
  TUI's entry points (`confed_tui::run` for `confed tui`, `confed_tui::pick_page` for
  the page picker), because the TUI builds on the CLI's context and commands. `confed-api` and `confed-converter` know nothing of each other or of
  SQLite.

### Module map

| Crate | Modules | Responsibility |
|---|---|---|
| `confed` | `main` | The binary; wires the CLI and the TUI together |
| `confed-cli` | `cli`, `commands/*` (including `instance/*`, `admin`, `space`, `user`, `mkdocs`, `restore`, `tree`), `context`, `output` (human+JSON envelope), `pageref`, `prompt`, `progress`, `changelog` | Commands and their output; no business logic |
| `confed-tui` | `app`, `tree`, `pane`, `conflict`, `picker`, `ui`, `term` | Interactive views over the same engine calls |
| `confed-core` | `config`, `session`, `state`, `pagestore`, `workspace`, `worktree`, `frontmatter`, `paths`, `sync/*`, `merge`, `resolve`, `reanchor`, `local`, `lock`, `interrupt`, `agent_docs`, `slug`, `comments`, `attachments`, `people`, `instance`, `crossmove` | State machine, DBs, filesystem mapping; every change to files and state, local ones (`mv`, `rm`, `resolve`, the agent contract) included, under the workspace lock |
| `confed-converter` | `storage_parse`, `dom`, `to_markdown`, `to_storage`, `mdblock`, `macros`, `blockmap`, `marks`, `selection`, `pretty` | Content conversion, macro preservation, block map |
| `confed-api` | `client` (trait), `admin` (`AdminClient`), `types`, `error`, `http`, `paginate`, `secret`, `wire::v1`, `mock` | The client contract and what both clients share |
| `confed-dc` | `lib` (`DcClient`), `inline`, `admin`, `space` | Data Center: REST v1, the inline-comment API, users/groups/permissions, space creation |
| `confed-cloud` | `lib` (`CloudClient`), `v2`, `admin`, `space` | Cloud: REST v2 (and v1 where v2 has no equivalent), users/groups/permissions, space creation |

## 2. Client abstraction: Cloud vs Data Center

```rust
#[async_trait]
pub trait ConfluenceClient: Send + Sync {
    fn capabilities(&self) -> &Capabilities;

    async fn whoami(&self) -> Result<User>;
    async fn get_space(&self, key: &str) -> Result<Space>;
    fn list_spaces(&self) -> BoxStream<Result<Space>>;

    /// Every page in a space (id, title, version, parent, position, status),
    /// bodies NOT included — bodies are fetched individually by the worker pool.
    async fn list_pages(&self, space: &SpaceId) -> Result<Vec<PageSummary>>;
    async fn get_page(&self, id: &PageId, body: BodyFormat) -> Result<Page>;
    async fn create_page(&self, new: &NewPage) -> Result<Page>;
    /// MUST send `version.number = expected_base + 1`; server rejects stale updates.
    async fn update_page(&self, id: &PageId, update: &PageUpdate) -> Result<Page>;
    async fn delete_page(&self, id: &PageId) -> Result<()>;
    async fn move_page(&self, id: &PageId, new_parent: &PageId, pos: Position) -> Result<()>;

    async fn get_labels(&self, id: &PageId) -> Result<Vec<Label>>;
    async fn add_label(&self, id: &PageId, label: &str) -> Result<()>;
    async fn remove_label(&self, id: &PageId, label: &str) -> Result<()>;

    fn list_attachments(&self, id: &PageId) -> BoxStream<Result<Attachment>>;
    async fn download_attachment(&self, a: &Attachment, dest: &Path) -> Result<()>;
    async fn upload_attachment(&self, id: &PageId, file: &Path, existing: Option<&AttachmentId>) -> Result<Attachment>;
    async fn delete_attachment(&self, id: &AttachmentId) -> Result<()>;

    fn list_footer_comments(&self, id: &PageId) -> BoxStream<Result<Comment>>;
    fn list_inline_comments(&self, id: &PageId) -> BoxStream<Result<InlineComment>>;
    async fn add_footer_comment(&self, id: &PageId, body: &Storage, reply_to: Option<&CommentId>) -> Result<Comment>;
    async fn add_inline_comment(&self, id: &PageId, anchor: &InlineAnchor, body: &Storage) -> Result<InlineComment>; // DC: private inline-comment API
    async fn resolve_comment(&self, id: &CommentId) -> Result<()>;                                                  // DC: inline threads only

    fn search_cql(&self, cql: &str) -> BoxStream<Result<SearchResult>>;
    async fn get_page_versions(&self, id: &PageId) -> Result<Vec<VersionInfo>>;
    async fn get_page_at_version(&self, id: &PageId, v: u32) -> Result<Page>;
}
```

Both implementations share one HTTP stack (`reqwest` + retry middleware) and differ in:

| Concern | `CloudClient` (REST v2) | `DcClient` (REST v1) |
|---|---|---|
| Base path | `/wiki/api/v2` (fallback to v1 for CQL search, labels ops) | `/rest/api` |
| Auth | Basic: email + API token | Bearer PAT (preferred) or Basic user+password |
| Pagination | Cursor (`Link` header / `_links.next`) | `start`/`limit` |
| Body formats | `storage`, `atlas_doc_format` (ADF) | `storage` only |
| Inline comments | Full API (list/create/resolve) | List via v1 comment expansion; create, reply and resolve through the undocumented `rest/inlinecomments/1.0` plugin API (0.5.0) |
| Page properties | v2 content-properties API (not used) | v1 content properties (not used) |
| Space id | Numeric `space.id` required by v2 endpoints | Space key used directly |
| Flavor detection | `*.atlassian.net` host, or probe `GET /wiki/api/v2/spaces` | Probe `GET /rest/api/space` |

Capability gaps are surfaced through `Capabilities`:

```rust
pub struct Capabilities {
    pub flavor: Flavor,                 // Cloud | DataCenter
    pub inline_comment_create: bool,    // both (DC: private plugin API)
    pub comment_resolve: bool,          // both (DC: inline threads only)
    pub adf: bool,                      // Cloud only (we still sync in storage format; see 03)
    pub max_request_concurrency: usize, // default 4 (Cloud), 8 (DC)
}
```

Commands never branch on flavor directly; they branch on capabilities, and unsupported
operations fail with exit code `9 UNSUPPORTED` and a message naming the flavor gap.

**Format decision**: even on Cloud we fetch and push `storage` format, not ADF. One
converter, one merge base representation, and DC parity. ADF is revisited in
[ADR-0007](ADR-0007-editing-existing-comments.md).

### HTTP stack (shared)

- `tokio` + `reqwest` with a retry layer: exponential backoff with full jitter
  (250 ms · 2ⁿ, cap 30 s, max 6 attempts) on 429/502/503/504 and connect errors;
  always honor `Retry-After` when present; retry non-idempotent requests (POST/PUT)
  **only** on connect-before-send errors.
- Bounded worker pool: a `tokio::sync::Semaphore` with `--concurrency N`
  (`CONFED_CONCURRENCY`, default per capabilities) gates all in-flight requests.
- A per-client pacer keeps Cloud under ~5 req/s (one request every 200 ms) to avoid
  tripping 429s in the first place; `--rate` / `CONFED_RATE` / the `rate` setting change it,
  and Data Center is unpaced unless asked. A 429 widens the gap adaptively, and its
  `Retry-After` holds back every request of the client, not only the one refused.
- `tracing` instruments every request (method, path, status, ms) at `debug`; secrets are
  wrapped in a `Secret<String>` newtype whose `Debug`/`Display` print `***`.

## 3. The sync model (three snapshots, like git)

For every page there are up to three bodies:

| Name | Lives in | Analogous to |
|---|---|---|
| **base** | `.state.db pages` — storage XHTML + rendered Markdown of the last *synced* version | git index / merge base |
| **local** ("ours") | the `.md` working file | working tree |
| **remote** ("theirs") | `.state.db remote_pages` — snapshot written by `fetch` | remote-tracking branch |

Per-page status is derived from hash comparison — `local_dirty = hash(local_md) ≠ base.markdown_hash`
(plus frontmatter-writable fields), `remote_ahead = remote.version > base.version`:

```
                         remote_ahead = false        remote_ahead = true
local_dirty = false      Unchanged                   Behind        (pull fast-forwards)
local_dirty = true       Modified      (push ok)     Diverged      (needs merge → push)
plus:  LocalNew (file without page_id) · RemoteNew (fetch found unknown page)
       LocalDeleted (file gone, base exists) · RemoteDeleted (fetch: page gone/trashed)
       Conflicted (merge produced conflict markers; recorded in state.db until resolved)
```

### Data flow per command

**init** — resolve base URL/credentials (precedence: flag → `CONFED_*` env → stored
session → the instance root's shared session → TTY prompt) → detect flavor → `whoami()` to verify → store credentials
(keyring preferred, `.session.db` 0600 fallback) → select space → create `.state.db`,
`.gitignore`, `CLAUDE.md`, `AGENTS.md`. Touches no page content.

**fetch** — `list_pages` stream → compare `(id, version)` with `remote_pages` → fetch
changed/new bodies with the worker pool → upsert `remote_pages` (+ attachment metadata
+ comment snapshots) in one transaction per page → record deletions. Never touches
working files or `pages` (base). Resumable: the page list is written to a `fetch_queue`
table first; completed ids are marked; an interrupted fetch continues where it stopped.

**pull** = fetch (unless `--no-fetch`) + materialize:

```
for each page in scope:
  Behind, local clean      → write new .md (body + managed frontmatter), update base
  RemoteNew                → create file at slugged path
  RemoteDeleted, clean     → delete file + attachment dir, drop from base
  Diverged                 → 3-way merge base/local/remote (see 03-conversion);
                             clean merge → write merged file, update base to remote version;
                             conflict → write conflict markers, mark Conflicted, exit 4
  local dirty & would clobber, not mergeable or --no-merge
                           → STOP: list files, show highlighted diff, exit 7
                             (--force overwrites; --merge is the default assist mode)
```

**push** — plan first, then apply:

```
plan:  scan working tree → statuses → ordered ops
       (creates parent-first; moves; body/title/label updates; deletes child-first;
        attachment uploads before body update of the referencing page; comments last)
verify: for every op, base.version must equal remote_pages.version
        (stale → exit 4 CONFLICT, tell user to pull) — optimistic concurrency
apply: worker pool; update_page sends version = base+1; on per-page 409 → record
       conflict, continue others, exit 8 PARTIAL at the end
commit: on success update `pages` (base) with the server's response body/version,
        rewrite the file's managed frontmatter (new version), append sync_log
```

`--dry-run` stops after `verify` and prints/JSON-emits the plan with rendered diffs.

### Sync engine invariants

1. `pages` (base) is only ever updated to a state the *server confirmed* (fetch result or
   push response). Never from local edits alone.
2. Every state mutation per page is one SQLite transaction (`StateDb::atomically`,
   `Workspace::atomically`); a killed process leaves a consistent DB and an idempotently
   re-runnable command. A fetch writes the whole listing in one transaction too.
5. Ctrl-C is honoured between pages, never inside one: the first raises
   `interrupt::request`, which fetch, pull and push check before each page, so a page's
   file and its base record are always written together. The command exits 130.
3. Working files are written atomically (temp file + rename) and never modified while a
   push is computing its plan (plan reads a snapshot of hashes).
4. `push` never uploads a page whose status is `Conflicted`.

## 4. Argument resolution (strict precedence)

One `ConfigResolver` in `confed-core` used by every command:

```
1. CLI flag                    --space DOCS
2. Environment                 CONFED_SPACE=DOCS      (CONFED_ + SCREAMING_SNAKE flag name)
3. Stored config               .state.db meta / .session.db
4. TTY prompt                  only if stdin is a TTY AND !--non-interactive AND !--json
   otherwise                   exit 2 (usage): "missing --space (or CONFED_SPACE); run
                               'confed init' or pass the flag"
```

`--json` implies `--non-interactive`. Every resolved value records its source; `confed
config --list` and `doctor` display it (`space = DOCS (from env CONFED_SPACE)`).

## 5. TUI

The TUI is a thin optional layer (all functionality exists headless):

- `confed tui` — space browser: tree of pages, status badges, preview pane; actions
  mapped to the same command implementations (pull/push/diff on selection).
- Merge assist: side-by-side 3-way conflict resolver inside `confed tui` (`pull` and
  `resolve` do not open it).
- Interactive prompts (init space picker, `push --interactive` confirmations) are plain
  line prompts; the only ratatui widget used outside `confed tui` is the page picker of
  `config --set rules_page_id`.


## 6. Where the implementation diverged from this design

Recorded here rather than quietly, so the next reader is not surprised.

**List operations return `Vec`, not `BoxStream`.** The trait as sketched above
used streams throughout. In practice the concrete type keeps the two clients,
the mock, and every call site markedly simpler, and the memory argument does not
hold: page *summaries* for a 10k-page space are a few megabytes, while the
genuinely large payloads — bodies and attachments — are still fetched one page
at a time by the bounded worker pool, and downloads stream straight to disk.
Pagination is handled inside the clients by two shared helpers, one per style.

**The trait grew, and some of it changed shape.** Comments come from one
`list_comments` rather than separate footer and inline lists, and labels are
plain strings. About fifteen methods were added as features needed them —
moves between spaces and their probe, finding a page by title, editing and
deleting comments, inline replies, user search, recent activity, folder parents,
space creation — and administration moved to its own `AdminClient`.
`crates/confed-api/src/client.rs` is the contract; the sketch above is not.

**Fetch concurrency is fetch-parallel, write-serial.** Page fetches run
concurrently through a `FuturesUnordered` sized by `--concurrency`, but results
are written to SQLite by a single consumer as they arrive. This keeps each
page's write atomic without a connection pool, and the network is the
bottleneck regardless.

**A page's filename is pinned only when the user chose it.** The design said the
filename is never the identity, which remains true. The refinement is in *when*
a server-side rename moves the file: confed compares the slug on disk against
the slug it would derive from the last synced title. If they match, nobody
renamed it locally and the file follows the server; if they differ, the user's
choice wins and only the title changes.

**`pages.local_path` is not unique.** Two pages swapping titles transiently want
the same path mid-pull. Uniqueness is a property of the filesystem, not of the
state database, and enforcing it there turned a legitimate operation into a
constraint violation.

## 7. Risks and mitigations

The decisions this note used to hold are now [ADR-0001 to ADR-0012](../adrs/).

## Top risks & mitigations

| # | Risk | Mitigation |
|---|---|---|
| R1 | **Converter fidelity** — storage format has a long tail of macros/layouts; a bad round-trip corrupts real pages | Block-level patching (ADR-0016 §3) bounds damage to edited blocks; preserved fences for everything unknown; corpus snapshot tests from day one; `push --dry-run` shows the exact storage diff; `sync_log` + server version history make every push revertible (`confed log` → restore) |
| R2 | **DC inline-comment API gaps** — the public REST API has no inline create/resolve | Since 0.5.0 confed uses the undocumented `rest/inlinecomments/1.0` plugin API for inline create, reply and resolve; it warns on majors other than 9 and maps 404/405 to exit 9. Resolving a *footer* comment on DC is still exit 9 |
| R3 | **Cloud rate limits** on large-space clone (thousands of pages + attachments) | Bounded pool + adaptive token bucket + `Retry-After`; resumable `fetch_queue`; `--since` incremental fetch |
| R4 | **Re-anchoring wrongness** for inline comments after heavy edits | Conservative matching thresholds; orphan rather than mis-anchor; never moved to another occurrence of its text; never delete server-side. A property test on a perturbed corpus is still to write |
| R5 | **Keyring absent** (headless/CI) | Automatic sqlite fallback at 0600 + doctor warning; document `CONFED_TOKEN` as the CI-preferred path (no persistence) |
| R6 | **Path/slug edge cases** (unicode titles, case-insensitive filesystems, long paths on Windows) | Slug rules in ADR-0015 §1; collision suffixing (`~<id>`); case-insensitive collision and Windows device-name tests; CI matrix incl. Windows. A property test on the slugger is still to write |
| R7 | **Schema evolution** of `.state.db` / frontmatter / JSON output | Explicit schema versions in all three (`meta.schema_version` with stepwise migrations, frontmatter `confed.schema`, the envelope's `schema_version`); JSON schema files versioned in docs. No separate migrations table |
