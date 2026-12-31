# Changelog

All notable changes to confed are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## Versioning policy

Before 1.0, breaking changes bump the minor version. Two things are versioned
separately from the crate and are part of the compatibility contract:

- **`confed.schema`** in `--json` output. Adding a field is not breaking;
  removing or renaming one bumps the schema and the minor version.
- **The `.state.db` schema.** A newer database is refused rather than migrated
  downward, with a message telling you to upgrade confed.

`confed version --json` reports all three, and `confed version --changelog`
prints the section below that describes the binary you are running: the release
notes are compiled into it, so no network access or checkout is needed.

## [Unreleased]

## [0.26.0] - 2026-12-31

confed answers more about itself, and its errors name every cause. Workspaces, pages and
the JSON envelope are unchanged. Code that builds on the library crates needs the renames
at the end.

### Added

- **`confed --version`** prints the commit, the time of the build and the compiler below
  the version; `confed version` and its JSON have them too (`commit`, `built`, `rustc`).
  `-V` prints the version alone.
- **`confed --changelog`** and **`confed --full-changelog`** print the release notes of this
  version, or of every version.
- **`confed --agents-help`** prints everything an agent needs in one document: the rules of
  a workspace, then every command with its flags. `--flavor dc` gives the rules for Data
  Center.
- With `--json`, each of these flags answers in the usual envelope. `confed commands
  --json` lists them under `flags`.

### Changed

- An error says what confed was attempting and then every cause: `pushing changes: network
  error: could not connect: …`. Exit codes, `kind` and hints are as they were; a script
  that compares whole messages may need a change.
- `confed --json` without a command answers with the error envelope, exit code 2.

### Fixed

- A refusal of `confed instance mv` named its category twice (`network error: network
  error: …`).
- Two messages had a run of spaces in them: a keyring credential that cannot be moved, and
  a link `confed mkdocs` cannot make on Windows.

### Library crates — breaking

- `confed_api::VersionInfo` is `PageVersion`, and
  `confed_api::wire::space_key_from_display_url` is `display_url_space`.
- `confed_api::ApiError::from_status` takes the body as `&str`; `wire::v1::probe_move`
  returns the `Probe` itself.
- `confed_core::comments::parse` returns the `Sidecar` itself. `confed_core::interrupt` has
  the type `Interrupt` in place of its functions, and `SyncEngine::with_interrupt` takes one.
- `ConfedError::Network` has the fields `message` and `source`; `OpenDatabase` and
  `Response` are new. No error's message repeats its source's: print one with
  `confed_core::error::with_causes`.
- `confed_cli`'s `Output::from_data` is `from_result`; `Output::empty` and
  `Context::set_secret` are gone. Command handlers and `TuiLauncher` return `anyhow::Result`,
  `Failure` classifies their errors, and `Cli::command` is optional.

## [0.25.0] - 2026-12-01

The fixes from the first run against a live Confluence Cloud site (#119). Several of them
stopped confed from changing content on the server it should have left alone: links,
inline comments, emoji, invisible characters and numbered table rows that an edit of
their paragraph destroyed on Cloud. The first pull after upgrading re-renders the pages
the converter now reads differently (converter version 20).

### Fixed — content changed or lost on the server

- **Page links are written by title on Cloud too.** Cloud drops the id of a page link
  written by id (`<ri:page ri:content-id="…"/>` becomes `<ri:page />`, a link to
  nothing), so editing any paragraph or comment with a link to a page in the workspace
  destroyed the link and its text.
- **Inline-comment markers others added are kept.** Cloud adds a marker without a new page
  version; the base never had it, so a push of any edit on the page orphaned the thread.
  A fetch that finds a page's comments changed, and every push, now take such markers in.
- **Markers of comments the file does not show are kept**, with `comments.marks off`,
  after `pull --no-comments`, or with a mark deleted by hand: push places them by finding
  their text again, and says when it cannot.
- **A `<!--c new …-->` draft is not posted twice** after a lost answer: body drafts are
  journaled and looked for on the page, as sidecar drafts are.
- **A page renamed on the server never takes a sibling's file.** Every tracked page keeps
  the name it has on disk; names are compared as macOS and Windows compare them. Before,
  the sibling's unpushed edit was lost and `push --allow-delete` would have deleted it.
- **Cloud emoji** (`ac:name="blue-star"` with `ac:emoji-fallback`/`ac:emoji-id`) read as
  themselves instead of 💙, and an edited paragraph gets its emoticon elements back. A
  custom emoji keeps its block as a fence.
- **Named entities** — `&zwnj;`, `&zwj;`, `&shy;`, `&lrm;` and every HTML 4 entity — are
  their characters; an edit no longer uploads `&amp;zwnj;` or deletes `&shy;`. Em and
  thin spaces are kept.
- **Numbered table rows** are no column: an edited row gets its number cell back, and
  every edited row keeps its cells' kinds (a first row of data no longer becomes headers).
- **A note panel stays a note panel.** It read as `> [!NOTE]`, like an info panel, and
  came back as one when edited; it now reads as `> [!IMPORTANT]`.
- A comment on a line's first word covers the whole word on the server.
- A page moved on the server while it had local edits follows the move: Cloud moves a page
  without a new version, so it stayed where it was, and the push that sent the edit moved
  it back.
- **A comment is never moved to another occurrence of its text.** Deleting the sentence a
  comment is on orphans it, with a warning. Before, the other occurrence could take it —
  at once, or, with two alike paragraphs, at the next `comment list --refresh` or pull,
  since Cloud goes on calling such a comment open for a while — and the next edit of that
  paragraph moved the thread on the server.
- Smart links (`data-card-appearance`), ticked tasks' ids, editor panels'
  `containerLevel`, and link and image titles survive an edit.

### Fixed — Cloud

- Comment replies are posted (they named both the page and the parent, which Cloud
  refuses), read (Cloud lists only the top of each thread), and deleted with their
  comment. Footer comments can be resolved.
- Attachments are uploaded with a media type: a new version of an attachment was refused
  with 415, and first uploads had no preview.
- An inline comment's selection is sent with plain spaces where the page has
  non-breaking ones; Cloud refused it with a bare 400.
- A wrong or revoked token is exit 3 (Cloud answers 403 on v1 and 404 on v2, not 401).
- A page at the top of the workspace is created at the top of the space
  (`root-level=true`), not under the home page.
- Moving a page to the top, or `mv --position`, never puts it inside a folder; `clone
  --root` reaches pages in folders under the root; `mv --position` counts from the
  server's order.
- Labels changed on the server reach the workspace: a pull that names a page, `--force`,
  `--reset` and `fetch --page` read them, and status shows such a page as behind. A
  labels-only change is pushed without a body or a new version.
- An archived page leaves the workspace like a deleted one.
- Page authors and comment authors show by name, not account id (also in `confed log`,
  whose JSON keeps the id as `author_id`), including what confed itself just created and
  the marks a pull or a refresh writes.
- A page that the server stores differently after a push (a macro's parameters
  reordered) is taken in, so the next edit does not resend it.
- A page whose whole body is in a layout is editable: single-column sections read as
  Markdown, with the layout kept around them.
- An http address for a Cloud site, or one without `/wiki`, is refused (exit 2) with the
  address to use; a web page in an error is named by its title, not quoted whole. The docs
  say that Cloud needs a classic API token (not a scoped one) and how to remove a stored
  credential.
- Admin: dry runs refuse what Cloud refuses; an unknown account id is an unknown user;
  group members are read back until they show the change.

### Changed

- **JSON schema 2.** Two results no longer change shape with a flag (#108): `new --push`
  reports the fields `new` does, with `push` beside them (they were nested under
  `created`), and an unset setting is `value: null, source: "unset"` in both `config
  --get` and `config --list` (`--get` said `source: null`, `--list` said `value: ""`).
- **A pull blocked by local work pulls everything else.** The pages it left alone are
  named in the message and in `result.skipped_dirty` (path, page id, reason), the
  command still exits 7, and the hint offers a way out for a page removed on the server.
  A page whose file is deleted and whose page is gone is simply forgotten.
- A page in scope that is still conflicted makes `pull` exit 4 again, listed in
  `result.conflicted` with `"ops": ["unresolved"]`.
- `status` counts attachments waiting to be pushed (`attachments_pending`; not clean,
  `--exit-code` 10) and names a file moved by hand.
- An edit typed after a blank line on a page whose body was empty — what `confed new`
  leaves — no longer shows the page as modified after every push.
- A label with a space is refused before pushing (exit 2).
- A relative `.md` link that names no file is a warning in `push` and `push --dry-run`;
  two new pages linking to each other in one push are linked.
- `mv <page> <dir>/` moves into the folder; `mv` keeps a page's title when only its
  folder changes. `attach --rm --push` deletes only the file named.
- A page that leaves a `--root`/`--label` workspace's scope leaves the workspace.
- `.state.db` and `.pages.db` are created readable by their owner only.
- `push --dry-run` losses come from the patch itself; `diff --conf-format` diffs block
  by block; `export --format html` copies each page's files; `export` of a path that names
  no page exits 6.
- `instance add` refuses to re-point a registered space without `--force`; `instance mv
  --before X` needs no destination; `--exclude` takes a comma list; `instance status`,
  `pull` and `push` warn of an unfinished move. A cross-space move repairs a link the
  server's own rewrite broke, and `verified` gains `links_resolve`.
- Smaller fixes: `search 'a AND b'` searches words; `--role` with an unknown role, a
  missing grantee and `user groups` of an unknown user name their `kind`; `revoke --role`
  of no role sends nothing; mark line numbers count from the top of the file; a
  hand-edited `page_id` is tampering, not a deletion; Windows device names with an
  extension are escaped (`CON.txt`).

### Internal

- A live suite for Cloud (`make test-live-cloud`, `docs/testing-live.md`): every endpoint
  `confed-cloud` calls, and the CLI end to end — init, sync, attachments, editor-made
  pages, comments, moves between spaces, admin — against a throwaway site;
  `CONFED_LIVE_CLOUD_SCALE=1` adds a 600-page clone.
- `MockClient` behaves like Cloud where it mattered: link ids dropped, markers added in
  place, folders, archived pages, reordered macro parameters, refused inline comments,
  authors named by account id, inline comments answered without their occurrence.
- `confed-api`: `PageSummary` gains `container_id`, and `ConfluenceClient` gains
  `container_parent`. `ConvertOptions::links_by_title` is gone (page links always go by
  title when it is known).

## [0.24.5] - 2026-12-01

Dependency updates; nothing confed does changes.

### Changed

- **Dependencies updated:** `similar` 3, `quick-xml` 0.42, `rusqlite` 0.43, `zstd` 0.14,
  and the patch releases of `clap`, `clap_complete`, `globset`, `unicode-width`, `uuid`,
  `zeroize` and `walkdir`. The bundled SQLite is unchanged (3.54.1).

### Internal

- `similar` 3 takes Git-style shortcuts in its Myers diff, which can align text
  differently. The converter, which uses it to keep unchanged storage blocks on a push
  and to carry inline marks across a re-render, asks for the exact Myers it had before
  (`Algorithm::RawMyers`), so a push writes the same storage as 0.24.4.

## [0.24.4] - 2026-11-28

The last of the review's triage list (#85), apart from a check that needs a live Cloud
site.

### Changed

- **Cloud: a page under a folder, whiteboard or database** is placed at the top of the
  workspace with no `parent_id`, instead of naming a parent no file stands for, and a
  push never tries to move it back under that id. Every fetch names such pages in a
  warning, and `fetch --json` lists them under `under_containers`.

### Fixed

- Waiting for a move between spaces to finish read every page of the moved subtree with
  its body on each poll; it now reads where each page is, without the body.
  `confed-api` gains `get_page_summary`.

### Internal

- The link rewriter of a move moves out of `crossmove.rs` into a module of its own, with
  a property test over generated storage: it always returns, changes nothing it does not
  count, and a second pass changes nothing.

## [0.24.3] - 2026-11-28

The fix 0.24.2 carried, published: 0.24.2 was tagged but its release stopped on a
failing test, so it has no binaries.

### Fixed

- Cancelling a running push or pull in the TUI stops it at the next page boundary
  instead of dropping it mid-page (as described under 0.24.2).
- The TUI's tests no longer race on the process-wide stop request, which failed the
  0.24.2 release on Windows.

## [0.24.2] - 2026-11-28

### Fixed

- Cancelling a running push or pull in the TUI dropped it wherever it was, which could
  fall between a page's request and its record: the page updated on the server with
  nothing in the workspace knowing it. A cancel now stops the job at its next page
  boundary, as Ctrl-C does in the CLI (#85).

## [0.24.1] - 2026-11-27

Fixes from the review's triage list (#85), mostly in what an interruption leaves
behind.

### Fixed

- A comment draft whose post reached the server but whose answer was lost was posted
  again by the next push. Posts are journaled now, and a lost one is found on the page
  and adopted instead.
- Two workspaces on one Data Center with different personal access tokens and no
  username shared one keyring entry, and the second `init` replaced the first's token. A
  token with no user now has an entry of its own (named by a fingerprint, not the
  token); stores saved before keep theirs.
- After a move between spaces, a page whose link fix failed was never retried when it
  also held a link that reaches nothing.
- `instance abort` missed a rename whose answer was lost, leaving the page under the
  move's title.
- A `&nbsp;` between two blocks of a preserved `confluence` fence was dropped from the
  fence, and from what an edit to it uploaded.
- The TUI's push plan did not scroll, so a long plan hid the line that confirms it; it
  scrolls now, with the confirm line always in sight.

### Security

- The copies of a secret confed makes — the one handed to the keyring, a request body
  carrying a password — are wiped once used.

## [0.24.0] - 2026-11-27

Old versions can be read, compared and restored; a fresh clone of a workspace no longer
needs `pull --force`; part of a space can be cloned; and an edit to one cell or one list
item no longer rewrites the whole table or list.

### Changed

- **Cloud requests are paced** at about five a second, so a long pull avoids 429s instead
  of only surviving them. `--rate` (`CONFED_RATE`, the `rate` setting) changes it for
  either flavor, `0` for no limit; Data Center stays unpaced unless asked. A 429's
  `Retry-After` now holds back every request in flight, not only the one refused (#78).
- **After a fresh clone or a deleted `.state.db`, `pull` takes each file back** on the
  version its frontmatter names, instead of stopping for `pull --force`: a file as it was
  rendered is `unchanged`, an edited one `modified` (or merged), and nothing is
  overwritten. The files are listed under `adopted` (#68).
- **`diff --version` and `restore --version` take a page version.** On those two commands
  `--version` is no longer confed's own; `confed --version` and `confed version` still are.
- The converter renders emphasis that begins with punctuation right after other emphasis,
  and a code span right after another, as inline HTML; the converter version moves, so the
  next pull re-renders clean pages (#64).

### Added

- **`confed restore <page> --version N [--push]`** writes an old version into the file as
  a local change; **`confed log <page> --show N`** prints it as Markdown; **`confed diff
  <page> --version N`** compares the file with it (#67).
- **`confed clone --root <page>`** and **`--label <label>`** sync part of a space; the
  limit is stored (`scope_root`, `scope_label`) and every later fetch and pull keeps to
  it (#69).
- **`push --dry-run` reports `losses`**: each edited block whose base holds what Markdown
  cannot spell — a coloured span, column widths — which regenerating it drops (#66).
- `comment reply --push` and `comment resolve --push` report their counts under `push`, as
  `add --push` does; `result` stays, as the old name. `comment list` of a tracked page says
  `source: local` (#108).

### Fixed

- **An edit to one cell of a table, or one item of a list or task list, keeps every
  other row or item byte for byte**, and the table its column widths and attributes;
  before, the whole block was regenerated (#65).
- Emphasis that begins with punctuation right after other emphasis (`**a***(bar)*`), and
  two code spans side by side, lost their formatting when their block was edited (#64).
- `status --fetch` and `diff --remote` fetched without the workspace lock and showed a
  partly failed fetch as current; they now lock, and warn about pages they could not read.
- A character XML forbids is refused with its Markdown line, instead of the server
  refusing the whole body.
- A page created on the server whose label was then refused was reported as a failure,
  so the next push tried to create it again.
- A DELETE retried after a gateway error, and finding the page gone, reported 404 for a
  delete that had worked.
- `resolve` reported `draft: true` with nothing queued; cancelled `rm` and `config` results
  dropped `dry_run` and `key` (#108).
- `config --set rate` was stored but not read back.
- `instance remove --delete-files` deleted a workspace with unpushed attachments, or one an
  unfinished move still needed; `instance adopt --move-credentials` removed credentials of
  another account than the one it shared.
- A space key in lower case works when the space is known; attachments that Windows, or a
  system whose file names ignore case, cannot keep are left out with a warning; the rules
  copy in the agent files is capped at 20,000 characters and names who last changed it.
- `status` no longer reads every page body, and pull looks pages up by id: on 5,000 pages
  `status` went from about 195 ms to 105–180 ms (#47).

### Tests

- A property test of the sync engine: random sequences of edits, pulls, pushes and
  resolutions, checked against three invariants after every step (#48). A round-trip
  property that starts from storage as Confluence writes it (#64). The mock refuses a
  duplicate title in a space and can fail one page's updates (#49).

## [0.23.0] - 2026-11-27

The fixes from the review of 0.21.0 and 0.22.0, and from an agent's editing session on
Data Center: merges and conflicts that lost or uploaded the wrong text, commands that
deleted or sent more than they were asked to, converter round trips that lost markup on
an edit, and moves between spaces that could strand their journal. And the first release
that publishes binaries: the macOS builds had been refused since 0.20.0.

### Changed

These change what a script sees; before 1.0 they bump the minor version.

- **A 403 is a permission, not a bad credential**: exit 7 with `errors[].kind`
  `no_permission`, naming the request, where it was exit 3 with a hint to re-run
  `confed init`. A sign-in page answering in place of the API is named as one (#54).
- **`rm --push` asks before it removes anything**, and unattended (`--json`, no terminal)
  it needs `--yes`, or exits 2 and changes nothing (#24).
- **A scope argument that selects no page exits 6**, naming it, in `pull`, `push` and
  `diff`; a folder (`Handbook`, `Handbook/`) now selects its pages and `.` the current
  directory (#25).
- **A base URL on another server than the session's is refused** (exit 2) unless a token
  is given with it — from `--base-url`, `CONFED_BASE_URL` or the config. The stored
  credential is only ever sent to the server it was stored for (#5). `config --set
  base_url` to another server needs `--force`, and `config --set` validates `flavor` and
  `concurrency` the way their flags are (#50).
- **A fetch that would mark most of the space deleted stops** (exit 7, `mass_delete`) and
  marks nothing; `--allow-mass-delete` on `fetch` and `pull` lets it through (#44). A page
  missing from one listing is asked for by itself before it is marked deleted (#21).
- **Labels are lowercase**, as Confluence stores them, so changing only a label's case is
  no change (#45).
- **`confed new` scaffolds an empty body**: Confluence shows the title above it (#96).
- **The converter keeps more blocks as they are.** A block holding a status lozenge, a date
  (`<time>`), a link by id to a page the workspace does not know, or a file attached to
  another page is now a `confluence` fence, which goes back byte for byte (#34, #61, #36,
  #37). An admonition's title is written on the alert line, `> [!NOTE] Title` (#39); an
  `expand` is written GitHub's way, its blocks apart (#41); emphasis that hugs punctuation
  and a letter is written as `<strong>`/`<em>`/`<del>` (#38); an anchor keeps its spaces
  (`#Section%20One`) (#35). The converter version moves, so the next pull re-renders clean
  pages with these rules.
- **Bare URLs and e-mail addresses are text** in the Markdown, as Confluence stores them;
  write a link as `<https://…>` or `[label](…)` (#81).
- `confed-api`: `PageSummary.labels` is `Option<Vec<String>>` (`None` where a response
  carries no labels), and a 403 is `ApiError::Forbidden` (#22, #54).

### Added

- **`confed instance journal`** lists the moves between spaces the journal holds, and
  `--discard ID` drops one that neither `resume` nor `abort` can finish. The stored plan
  carries a version, and a plan written by a newer confed is refused (exit 7) (#59).
- **`confed comment prune-markers <page>`** removes the inline-comment markers deleted
  comments left in a page, keeping their text, as one new version (#94).
- **`push --allow-empty`**: an empty file is no longer uploaded over an attachment that has
  content without it (#95).
- `push --json` reports each page once in `pages` — ops, versions, files, what was skipped
  or failed — beside the existing lists (#98); `warnings` names a page whose body went up
  regenerated whole (#43), an open inline comment the push will orphan (#92), and a comment
  mark carried in from another page, which is left out of the upload (#93). A dry run names
  the parent of each page it would create (`created[].parent`) (#97).
- `attach --rm --json` says the server delete still needs `--allow-delete` (`needs`, and a
  warning) (#91).
- `diff` shows new and deleted pages, as `added` and `deleted`, and counts them for
  `--exit-code` (#26).
- `status`, `pull` and `push` in a member workspace warn when it is part of an unfinished
  move between spaces, and say how to finish it (#60).
- `init` and `doctor` warn about a plain `http://` base URL that is not this machine (#55);
  `doctor` reports a session stored for another server than the workspace's (#5).
- `--help` lists a command's own options first and the global ones under their own
  heading (#74).
- Release archives for Linux, macOS and Windows, with SHA-256 sums — including static
  `*-linux-musl` builds that run on older distributions — and a README section on which to
  take (#11, #71, #70).
- `SECURITY.md`: how to report a vulnerability privately (#84).
- A JSON schema for every command's result — `new`, `mv`, `rm`, `attach`, `comment`,
  `open`, `spaces`, `user`, `config`, `export` and `completion` had none — and a test that
  fails when a command has none (#53).

### Fixed

**Sync**
- A clean merge left the page `unchanged`: its local half was never pushed and the next
  pull overwrote it. It is now `modified` and pushes (#2).
- A second pull on a conflicted page merged over its markers and let push upload them. A
  conflicted page stays conflicted until `confed resolve` (#3), and push refuses any body
  that still holds a conflict hunk, whatever its recorded state (#12).
- Two pages could be placed on one file — a page whose parent is not listed and a
  top-level page with the same slug (#4).
- A cross-space move dropped edits made to a moved page after the plan (#8); a pull of the
  source after an interrupted move left a journal entry nothing could finish (#31);
  `abort` succeeded while a move the server had accepted was still running (#32).
- The push that created a page did not upload the files already in its sidecar (#87), and
  `attach` with a file already in the sidecar emptied it and uploaded it empty (#88).
- pull removed the whole sidecar of a page deleted on the server, files confed never wrote
  included (#13).
- A page moved, renamed or reordered on the server was not followed locally, and a later
  push moved it back (#14); a renamed parent left its children's folder behind (#90).
- Removing `parent_id` was reported as pushed but did not move the page; the page is now
  made top-level (#15). A local parent change was dropped by a merge (#16). A new child
  was created at the top of the space when its new parent failed (#19).
- A file saved with CRLF line endings read as modified (#17); table padding read as a
  change to `diff` and made the next push regenerate the whole body (#89); a stale block
  map regenerated the whole body (#43).
- One failed attachment or comment aborted the push and discarded the report of what was
  already pushed (#18).
- push uploaded a dead relative `.md` link to a page that was not pulled (#20).
- Cloud: every page listing overwrote the stored labels with an empty list (#22).
- A file saved while push or pull was running was overwritten (#46).

**Commands**
- `confed mkdocs` deleted `<workspace>/docs/` whatever it held (#6).
- `pull --label`/`--cql` that matched nothing pulled the whole space (#7), and one that
  matched more than 500 pages was cut short without a word; up to 10,000 are read, with a
  warning beyond (#73).
- `instance mv --push-first --dry-run` pushed for real (#9); `instance mv --dry-run` moved
  a file that was never pushed (#28); `instance mv` panicked when the destination
  workspace would not open (#30); `instance push --yes` left out a space whose plan was
  refused (#29); the move plan missed a home page below a moved root (#58) and checked new
  titles against the destination only (#57); the link fix rewrote `<ri:page>` inside code
  samples (#33).
- `rm --push`, `new --push` and `attach --push` exited 0 when the server refused (#23).
- `init` and `doctor --fix` overwrote a hand-written `CLAUDE.md` or `AGENTS.md`; confed
  now keeps the owner's text and writes its contract in a block of its own (#27).
- `export --format html` wrote storage markup into the page as it was (#51).
- `attach --rm` took a name with path separators (#75).
- On macOS and Windows, `confed mv` into another space's folder did not point at
  `confed instance mv` (#10).

**Converter**
- A page link with an anchor went back as a dead relative link (#35); a heading ending in
  `#` lost it (#80); `<ol start="5">` lost its start (#79); a bullet starting with `[x]`
  turned its list into a task list (#40); a code macro in the language `confluence` went up
  as live markup (#63); a `<details>` written with blank lines was mangled (#62).

**API and terminal**
- A paginated listing that hit its request limit returned a partial list as complete; it
  is now an error, and a repeated cursor is reported as one (#77).
- Control characters from the server reached the terminal; human output shows them
  escaped (#52).
- From the review's triage list (#85): a title or parent changed on both sides of a merge
  is now a warning, not a trace line; `comment rm A B` deletes what it can and reports the
  rest; `push` no longer prints "Nothing to push." under a failure; `--select` applies to
  the error envelope; `open` needs no credential; a pushed page's space key is the
  server's, not the larger of two strings.

### Security

- The stored credential could be sent to another server through `--base-url` or
  `CONFED_BASE_URL` (#5).
- `.session.db` existed with the umask's mode for an instant before it was restricted to
  0600; it is now created 0600 (#56).
- A request path with a backslash or a control character could climb past the `.`/`..`
  guard to another endpoint (#76).
- `url` is updated to 2.5.9 for RUSTSEC-2026-0592.
- The workflows' actions are pinned to commit SHAs and read-only by default, and a release
  waits for all of CI on the tagged commit (#82, #72).

## [0.22.0] - 2026-11-11

Administration without a script around it. Creating a space with a group like another
space's took an agent eight shell calls, six of them piping confed's output through
`grep`, `python3` or `awk`; it is now three calls, or one, each of whose results
confirms its own change.

### Added

- **`confed admin perms copy --from SRC --to DST`** grants in one space what subjects
  hold in another: every subject's permissions (and role, on a Cloud site with roles),
  or with `--subject` one subject's, to itself or to the subject `--as` names. Nothing is
  revoked. `copied` has one entry per subject — `granted`, `already_granted`, and
  `held`, everything it holds in the destination afterwards — so a second run grants
  nothing and says so. `--dry-run` reads both spaces and reports the same.
- **`confed admin group create NEW --members-from OLD`** creates a group with the
  members of another, and `group add NEW --members-from OLD` adds them to one that
  exists. A group that exists already is exit 4 with `kind` `group_exists`.
- **`confed instance create KEY --permissions-from SRC`** gives the new space another
  space's permissions in the same command; `--map group:OLD=group:NEW` grants what OLD
  holds to NEW instead, and `--create-groups` makes a NEW that does not exist yet with
  OLD's members. All of it is checked before the space is created.
- **`perms list --subject S`** keeps one subject's permissions, and **`--compact`** gives
  one entry per subject with all its operations, each subject written the way `grant`,
  `revoke` and `--subject` take it. A listed Data Center user now carries the
  `username`. **`group list --match TEXT`** keeps the groups whose name contains it.
- **`instance spaces --space KEY`** keeps only the spaces named, and with `--remote`
  asks the server for each by its key instead of listing the site.
- **`--select` filters lists**: `[field=value]` after a key keeps the elements that
  match — `--select 'permissions[subject.name=writers].operation'` — with `!=`, several
  filters at once, and a list matching by any of its elements.
- **`confed commands --json`** prints every command with its arguments and flags, read
  off the command-line definition of the binary itself; `confed commands admin perms`
  narrows it. No workspace and no network are needed.
- **A `perms` command names its space as `KEY:`** (or a space URL) beside the subject,
  as well as with `--space`.
- **The root `CLAUDE.md` has an Administration section** — who can read a space,
  copying a group, copying a space's permissions, a new space for a new team — which
  `confed instance doctor --fix` writes into a root an older confed set up.

### Changed

- **A permission or membership change reports what it came to**, read back from the
  server. `perms grant` and `revoke` give `held`, every operation the subject holds in
  the space now. `group add` and `remove` give `members`, everybody in the group now,
  with `already_members` (or `not_members`) for whom nothing was sent.
- **A user that does not exist is reported per user**: `unknown_users` in the result
  and an entry in `errors` with `kind` `unknown_user`, where it was a bare 404. With
  several users named the others are still changed (exit 8). A group that does not
  exist is found out before anything is sent.
- **`--select '*'` over an object keeps its keys**: it gives `{key: value}`, where it
  gave an array of the values and lost them. Over a list nothing changes.
- **A `--select` that cannot be read** (an unclosed `[`) is exit 2 before the command
  runs.
- **For Rust callers:** `confed-api`'s `Principal` has a `username` field.

### Fixed

- **`confed admin` at an instance root failed with "missing API token"** when the root
  kept no shared credential — one adopted without `--move-credentials`, whose workspaces
  each keep their own — although every `confed instance` command worked there. `admin`
  now finds the credential the way those do: the root's shared one, else the first
  workspace's own.
- **A `perms` command with no space to act on said "missing space key"** and suggested
  `confed init`. It now exits 2 with `kind` `space_required`, names the spaces
  registered in the root, and asks the server nothing first.
- **The generated `CLAUDE.md` showed `--select spaces.*.result.clean` unquoted**, which
  zsh refuses with "no matches found" before confed starts. Every `--select` example in
  the generated files and the docs is quoted.
- **`instance.schema.json` rejected what `instance spaces --remote` prints**: it took
  a row's `status` for a clone's only, and did not allow `current` or `archived`.

## [0.21.1] - 2026-11-10

### Fixed

- **A pull no longer spends seconds on inline comments it cannot place.** Every pull
  re-checks where each inline comment sits in the page, and a comment whose text is
  gone from the page fell back to a similarity search that cost about half a second
  per comment on a long page — so a space with many orphaned comments took minutes
  over a pull with nothing to do. The search now reads the page once per position
  instead of diffing every window, about a hundred times faster, and finds and
  orphans exactly the comments it did before.

## [0.21.0] - 2026-11-10

The problems found in 0.20, and the rest of the first review's list.

### Changed

- **Ctrl-C keeps what was done.** `fetch`, `pull` and `push` stopped by Ctrl-C now
  return their outcome so far, marked `"interrupted": true`, with exit 130 — the pages
  already written or sent are listed, not lost from the result. Only commands that go
  through those page loops (`fetch`, `pull`, `push`, `clone`, their `instance` forms,
  and commands with `--push`) wait for the page in hand; every other command now ends
  on the first Ctrl-C, where before it said it was stopping and ran on to the end.
- **Under `--json`, a command line confed cannot read** (`confed --json nosuch`, a
  mistyped flag) is answered with the error envelope, exit 2, instead of clap's text on
  stderr. The envelope's `command` is `confed` when no command was named.
- **`attach`, and `comment add`, `reply` and `resolve` without `--push`** run with no
  credential, as `mv` and `rm` do.
- **A workspace that cannot be opened says why** — a database from a newer confed,
  locked, damaged — instead of "not a confed workspace", which sent people to `init`.
- **The token prompt refuses to read a secret** on a terminal that cannot hide what is
  typed (exit 2, pointing at `--token` and `CONFED_TOKEN`), rather than echoing it.
- **For Rust callers:** `confed-converter`'s `ConvertOptions` takes `PageLinks` (one map
  per kind of key) and `PageTarget` (`Id` or `Title`) for links, and `UserLink.id_attr`
  is a `UserIdAttr`. `confed-core`'s `FetchOutcome`, `PullOutcome` and `PushOutcome`
  have `interrupted`, and `interrupt::check` is gone.

### Fixed

- **A lost create could adopt somebody else's page.** The next push took any page with
  the same title and parent for its own. It now takes it only when its body is the one
  sent, or it is still version 1, by the signed-in user, made no earlier than the
  request.
- **Version-conflict detection never read the server's message** in practice: the body
  had been prefixed and cut short before it was parsed. It is judged from the body as
  the server sent it.
- **`resolve` could undo another confed's pull or push**: it wrote back a page record
  read before taking the lock. Both record and file are read again under the lock, and
  a page that changed meanwhile is refused.
- **A label change that failed after a successful update** left the base a version
  behind the server, and the next push was refused as stale. The base now follows the
  update, and the labels are still owed.
- **Atomic writes and downloads are synced to disk** before they replace a file, and a
  failed write or rename no longer leaves its temp file behind. The agent contract
  files are written atomically too.
- **`rm A B` removed A and then refused B**; every page is checked before any is
  removed, and a parent may go together with its children.
- **`mv` ignored a sidecar or children folder that could not follow** the page; the
  move is now undone.
- **Paths outside the workspace** — absolute, or climbing out with `..` — are refused
  by `new` and `mv` instead of being written there or quietly clamped to the root.
  Comment ids must be digits, and no API path may hold a `.` or `..` segment.
- **A pulled page reported the new version as its `from_version`.**
- **Migrations ran step by step**, so one stopped halfway left a partly new schema; it
  is one transaction now.
- **A cross-space move went on when its journal could not be written**, so a resume
  might ask the server to move again.
- **The TUI restored the terminal under itself** when a worker panicked; it now shows
  the worker's message in its status line instead.
- **Credentials are wiped from memory** when dropped, and the Authorization header is
  marked sensitive.
- **Push rebuilt the conversion context for every page**; it is kept while nothing it
  depends on changes, and a 1000-page push takes 1.8 s instead of 4.2. Attachments are
  hashed in chunks instead of read into memory whole.
- **A Confluence page whose title is a number** was linked as the page with that id.

## [0.20.1] - 2026-11-10

### Fixed

- **Markdown with many lines that start with a block tag crashed confed** with a stack
  overflow: a run of lines such as `<div>`, which CommonMark reads as an HTML block that
  is not well-formed, was read back as Markdown one line deeper at a time — 200 lines
  converted, 2000 aborted the process. Every line is escaped at once now. `<details>`
  nested thousands deep without blank lines, which overflowed the same way, is refused
  with its line number, like any other block nested past the limit.
- **The release workflow could not finish**: its x86_64 macOS build ran on a runner
  image GitHub has retired, and the release waited for every build. Both macOS
  binaries now build on Apple silicon.
- **Publishing to crates.io waited for nothing**, so an irrevocable publish could go
  through while the binaries or the tagged commit's tests failed. It now waits for a
  verify job (tests and a publish dry run of the tagged commit), every binary, and the
  GitHub release. The workflow can be run by hand to build and check without releasing.
- **The fuzz targets** start from seeds (the converter's fixtures, and the input behind
  each converter bug so far), the Markdown target checks what it writes the way storage
  from the server is checked, and CI builds them.

## [0.20.0] - 2026-11-10

Hygiene and maintainability: smaller units, a smaller public API, typed errors, a
lint and dependency policy, release binaries, and converter tests on generated input —
which found eight converter bugs, fixed here.

### Added

- **Release binaries.** A tag builds `confed` for Linux (x86_64, aarch64), macOS
  (x86_64, aarch64) and Windows (x86_64) and attaches the archives, with SHA-256 sums,
  to a GitHub release whose notes are the version's changelog section.
- **`make deny`** and a CI job: cargo-deny checks licenses, advisories, duplicate
  versions and sources against `deny.toml`.
- **`make fuzz`**: cargo-fuzz targets for the converter (`storage`, `markdown`), also
  run weekly in CI.

### Changed

- **For Rust callers of the crates** (the binary is unchanged by these):
  - `confed-api`: the administration calls (users, groups, space permissions) moved
    from `ConfluenceClient` to a new `AdminClient` trait, reached with
    `ConfluenceClient::admin()`. `MockClient` is behind the new `mock` feature.
    `ApiError::Network` is `{ message, source }` and keeps the underlying error;
    `ApiError::network` builds one from a message.
  - `confed-converter`: only the conversion functions and their types (at the crate
    root, with `MAX_DEPTH`, `SpanError` and `Side`) and the `marks`, `selection` and
    `pretty` modules are public; every other module is private, and comrak's types no
    longer appear in the API. `BlockMap::validate_spans` and `validate_md_spans`
    return `SpanError`; `SpaceOperation::parse` returns `InvalidOperation`.
  - `confed-core`: `sync` is split into modules, with the same exports; `BlockedPage`
    has a `kind` (`Blocked`), not serialized.
- **Dependencies:** `serde_yaml` (deprecated, with an unmaintained libyaml port) is
  replaced by `serde_norway`, its maintained fork, which writes frontmatter byte for
  byte as before. ratatui 0.30 replaces 0.29, dropping `lru` 0.12 (two soundness
  advisories) and the unmaintained `paste`. Unused dependencies are gone.
- **CI and releases build with `--locked`**, and one `[workspace.lints]` policy covers
  every crate.

### Fixed

- **A push exited 4 (conflict) for skipped pages whose reason merely mentioned a
  version**; it is now decided by why the page was skipped. And a 400 from the server
  counts as a version conflict only when its error message says the version is stale —
  not when it mentions a macro's or the API's version.
- **The rate-limit pacer never engaged**: clients start with no gap between requests,
  and a 429 doubled that gap of zero. A first 429 now sets a gap of 100 ms.
- **Converter**, found by the new generated-input tests:
  - A page of only spacer paragraphs was pushed back empty, and a paragraph added below
    them replaced them.
  - Three adjacent ordered lists, or two with a spacer paragraph between, fused into
    one list in the Markdown, so the page was regenerated whole on push.
  - A run of tildes in struck-through text broke the strikethrough on the way back.
  - `<strong>a</strong><strong>b</strong>`, as Confluence's editor writes it, came
    back as bold `a****b`.
  - A paragraph of nothing but line breaks gained a stray backslash.
  - A line that only looked like an HTML tag (`</u>` alone) sent the Markdown after it
    up as literal text.
  The rendering of affected pages changes, so the converter version moves and the next
  pull re-renders them.
- **Binary tests start from an empty environment** instead of a list of variables
  that had fallen behind.

## [0.19.0] - 2026-11-10

Robustness and layering: state written as whole transactions, errors no longer
swallowed, pulls that scale with the space, a lock that cannot be stolen, Ctrl-C that
leaves every page consistent, and the credential kept to the one host it belongs to.

### Changed

- **Exit code 130 (`INTERRUPTED`)**: Ctrl-C during `fetch`, `pull` or `push` now
  finishes the page in hand, records it, and stops; a second Ctrl-C quits at once. Run
  the command again to carry on. `envelope.schema.json` lists the new code.
- **The workspace lock is an operating-system lock** (`flock` on Unix, `LockFileEx` on
  Windows) on `.confed.lock`, released by the system when its holder exits. Two
  processes could both reclaim a stale lock before, and a live confed run by another
  user counted as dead. The file now stays in place; leaving it is harmless. confed has
  no `unsafe` code left, and every crate forbids it.
- **Local edits to the workspace moved into `confed-core`**: moving, renaming and
  removing a page (`confed_core::local`), finishing a conflict resolution
  (`confed_core::resolve`) and the agent contract files with their rules
  (`confed_core::agent_docs`). Each takes the workspace lock, which `confed mv`, `rm`
  and `resolve` did not before, and the TUI reaches them in core rather than through the
  CLI crate. For Rust callers, `page_convert_options` and `comment_convert_options`
  return a `Result`, and `BlockMap::validate_spans` takes the storage body.

### Fixed

- **State updates were not transactional.** A fetch's listing, the body, attachments
  and comments read for a page, a page's comments, a page deletion and a push's record
  of a page were each runs of separate statements, so a crash could leave half of one.
  Each is now one SQLite transaction; a first fetch of a large space is faster for it.
- **A busy or unreadable state database rendered pages with broken links** and
  recorded them as clean: the link, title and people maps silently fell back to empty.
  Those errors now stop the command. A stored body that will not decompress is an error
  too, instead of an empty page that a push would send.
- **Pull and push were quadratic in the size of the space**: rendering each page loaded
  and decompressed every page body, several times over. What conversion needs is now
  read once per command, without touching bodies; a 2000-page pull takes a sixth of the
  time it did.
- **An absolute link in a server response received the credential**, whatever host it
  named, in pagination and attachment downloads. The credential now goes only to the
  configured server's origin: a next-page link elsewhere is followed on that server, a
  download elsewhere is fetched without it, and any other API call elsewhere is refused.
- **`confed mv` and `confed rm` without `--push` demanded a credential** and failed
  without one, though they only change files. They now run offline, like `status`.
- **A deeply nested page crashed confed with a stack overflow.** Storage nested more than
  100 elements deep is kept verbatim in a `confluence` fence, byte for byte; Markdown
  nested that deep is refused with its line number.
- **A stale block map could panic** on a Cyrillic body: a recorded offset inside a
  multi-byte letter was sliced unchecked. It is now reported as stale, and the push
  regenerates the body as for any other stale map.

## [0.18.0] - 2026-11-10

A round of fixes for things that lost data or stopped work: duplicate pages and
attachment versions after a gateway timeout, pages no edit could push, Markdown that
came back changed, and servers confed could not reach.

### Changed

- **confed now needs Rust 1.89 or newer** (was 1.85). The SQLite bundled into
  `.state.db` handling had a published vulnerability, and the `rusqlite` release that
  fixes it requires 1.89.
- **Dependencies updated** to clear every advisory `cargo audit` reported: `rustls`,
  `rustls-webpki`, the bundled certificate roots (`webpki-roots`), `zstd` and SQLite
  (`rusqlite` 0.41, `libsqlite3-sys` 0.39).

### Fixed

- **A gateway error after a write could duplicate it.** A `502`, `503` or `504` was
  retried for every request, creates and uploads included; when the gateway gave up
  after Confluence had taken the request, the retry made a second page, comment or
  attachment version. Only requests safe to repeat (reads, deletes) are retried after
  one now. A `429` is still retried for everything, since it means nothing was done.
- **A push interrupted after the server created a page made it again next time.** A
  lost answer, a kill, or a failure reading back the stored body left the file without
  its `page_id`, and the next push created a duplicate. Each create is now recorded
  before it is sent; the next push looks the page up by title and parent and takes it
  up instead. The id is written to the file before anything else that can fail, and an
  edit made in between still shows as one and is pushed.
- **A bare `<br>` in a page stopped every push of it**, whatever was edited: the check
  run before upload refused HTML void elements that the parser itself accepts.
- **Prose that looks like a tag failed the push.** `Vec<T>` or `a <b` in a paragraph
  went up as an element that never closes, and the error gave a byte offset into
  storage. Inline tags that are not balanced within their block are sent as text; a
  bare `<br>` is sent as `<br />`. A body that still cannot be written names the
  Markdown line.
- **Headings lost their backslashes.** `C:\tmp` in a heading came down as `C:tmp`, and
  an escaped `\<T>` as a live tag. Only a heading's line breaks are removed now. The
  converter version is bumped, so the next pull re-renders affected pages.
- **`CONFED_JSON=1`, as the docs write it, was refused as a usage error**, and so were
  `CONFED_NON_INTERACTIVE=1` and `CONFED_SILENT=1`. These accept `1`/`0`, `yes`/`no`,
  `on`/`off` and `true`/`false`.
- **Large or slow attachment transfers always failed** once they took two minutes: the
  120-second limit covered the whole transfer. API calls keep that limit; a transfer now
  fails only after 120 seconds with no data moving, or when the server takes over ten
  minutes to answer an upload it has whole. Uploads are streamed from disk instead of
  being read into memory first.
- **A Data Center behind a company's own certificate authority was unreachable**, and
  the error did not say why. confed now trusts the operating system's certificate store
  as well as its bundled roots, and honours `SSL_CERT_FILE` and `SSL_CERT_DIR`. Network
  errors carry their cause (`invalid peer certificate: UnknownIssuer`), with a hint on
  how to trust the CA.

## [0.17.1] - 2026-11-10

### Fixed

- **`confed admin group create` failed on Data Center** with 400 "missing type id
  property 'type'": the server reads the body as a typed entity, and confed sent only
  the name. It now sends `"type": "group"` beside it.
- **`confed admin group members` on Data Center listed a group that does not exist as
  an empty one**, with exit 0, because the server answers both the same way. An empty
  listing is now checked against the group itself, and a missing group is exit 6, as
  `admin group add` already reports it.

## [0.17.0] - 2026-11-10

Starting a space used to mean leaving confed: the browser, or `POST /rest/api/space`
with a token of your own. An agent in an instance root could do neither, since it must
not read the root's credential. `confed instance create` does it with that credential,
and clones the new space as well.

### Added

- **`confed instance create KEY --name …`** creates a space with the root's shared
  credential, clones it into `ROOT/KEY` with its home page as `instance clone KEY` does,
  registers it and lists it in the root's `CLAUDE.md`. `--description` is plain text,
  `--private` makes a space only its creator sees, `--no-clone` only creates it. The
  result is `space` (`key`, `id`, `name`, `home_page_id`, `url`) and `cloned` (`dir`,
  `pages`). On a terminal it asks first, unless `--yes`.
- **`confed space create KEY --name …`** creates the space and nothing else, with a
  workspace's credential or `--base-url`/`--token`. `docs/reference/json/space.schema.json`
  describes its result.
- **`--dry-run`** checks the key, asks whether a space has it (archived and personal
  spaces included) and whether you may create spaces, prints the plan and writes nothing.
  Cloud says whether you may in `user/current?expand=operations`. Data Center has no API
  for it, so confed sends a create with the key `!`, which no server accepts, and tells a
  refused permission (403) from a refused key (400).
- **Errors can name what was refused**: `errors[].kind`, beside `code`. The space
  commands use `invalid_key` and `name_required` (exit 2), `key_taken`, `no_permission`
  and `dir_not_empty` (exit 7), and `clone_failed` (exit 8). The JSON envelope schema
  lists the field. A refused permission is 7, not 3, which is still a rejected credential.
  The generated `CLAUDE.md` says so.

### Fixed

- **A clone that stopped before its first fetch could not be finished.** `instance clone`
  skipped the workspace it had left as "already cloned", with no pages in it. A workspace
  that was made but never fetched is now cloned again. This is what finishes an
  `instance create` whose clone failed after the space was created.

## [0.16.0] - 2026-11-02

Who may work in a space used to be set in Confluence's administration screens, one
checkbox at a time. `confed admin` does it from the command line, with a dry run first.

### Added

- **`confed admin user`** creates, changes, disables, enables and deletes users, and
  lists a user's groups. A new user's password comes from stdin (`--password-stdin`) or
  a hidden prompt, never a flag, or the user is mailed a link to set one (`--notify`).
  It is never written to the `--log` trace. Data Center 8.4 or later; on Cloud, where
  accounts belong to the Atlassian organization, it exits 9 and says so.
- **`confed admin group`** lists, creates and deletes groups, lists their members, and
  adds or removes users. Several users at once are added one by one, and those that fail
  are reported in `errors` with exit 8.
- **`confed admin perms`** lists, grants and revokes space permissions as `target:key`
  operations (`space:read`, `page:create`), checked before anything is sent, for a
  `group:NAME`, a `user:NAME` or `anonymous`. On a Cloud site that uses space roles it
  lists and assigns roles instead (`--role`); a site in transition takes both. Data
  Center needs 9.1 or later for space permissions.
- Every admin write takes `--dry-run`; deleting a user or a group and revoking ask first
  on a terminal, unless `--yes`. The JSON result is described by
  `docs/reference/json/admin.schema.json`.

### Fixed

- The JSON envelope schema now lists the `user` command, whose envelopes it rejected.

## [0.15.0] - 2026-11-02

Moving every page of a space but its home page under a page given as a URL used to
take a dozen confed calls, a full pull and a script around them. It is now one dry run
and one move.

### Added

- **Several pages in one move.** `confed instance mv SRC1 SRC2 … DEST` moves several
  pages, and `--children-of PAGE DEST` moves every page directly under `PAGE` (`KEY:` for
  every page under the home page). It is one plan, checked as a whole, with one journal
  entry and one `resume` or `abort`. The pages keep their order, side by side under the
  destination. Each tree is moved by a request of its own, asked for and read back before
  the next, and the journal records each request as it is made, so a resume never asks
  twice.
- **Confluence URLs are page references** everywhere a page is accepted, in a workspace
  and from an instance root: `…/spaces/KEY/pages/ID/…`,
  `…/pages/viewpage.action?pageId=ID` and `…/display/KEY/Title`. `…/spaces/KEY` and
  `…/display/KEY` name the space: as a destination, its top. A URL on another server is
  exit 2.
- **A destination nobody has pulled is found and pulled for the move.** A page given by
  id or URL that no workspace knows is looked up on the server, which says its space.
  After fetching both spaces, `instance mv` pulls the pages it names that a workspace
  lacks, with the pages above them (and, for pages to move, the pages under them), and
  nothing else. They are listed in `result.pulled`.
- **A dry run shows the whole plan even when the move cannot run.** Problems are listed
  in `result.blocking`, one object each, with `kind`, `message` and the page. A taken
  title also has `existing_page_id` and, when that title is free, `suggested_title`.
  The exit code is still 7. A real run that is refused returns the same.
- **`result.renamed`** lists every page whose title the move changes, with `from_title`,
  `to_title` and `reason` (`conflict_suffix`, `title_map`, `destination_path`). Pages
  under a renamed page are not in it. The text output lists the renames too.
- **`result.verified`**, after a move: how many pages are tracked in the destination
  and in no other workspace, what the source still tracks, and whether both workspaces
  are clean. `result.summary` counts pages, trees, attachments, comments, renames,
  links and blockers. The text output lists a move of more than 30 pages by its trees;
  `-v` lists every page.
- **`confed instance locate PAGE…`** says where pages are: space, workspace, path, state
  and versions. `--remote` also asks the server, for pages not pulled anywhere.
- **`confed tree [PAGE]`** and **`confed instance tree PAGE|KEY:`** list the pages under
  a page (`--depth 1` for its children), as the server nests them, with ids and titles.
  Only pages are listed, never other files in the workspace. `--remote` lists the
  server's pages now.
- **`status --summary`** (and `instance status --summary`) gives counts by state, the
  last fetch time, and the first pages that differ, not every page.
- **`--select PATH`**, a global flag, prints only part of the JSON result, so no `jq`
  or script is needed: `--select spaces.*.result.clean`, `--select summary,renamed`.
- **`--progress jsonl`** (`CONFED_PROGRESS`) prints progress as JSON lines on stderr,
  also under `--json` and in every space of an instance command. Each stage reports
  when it starts and ends, with `stage_ms`, so a slow pull shows where its time goes.
  The fetch now also reports looking up mentioned people, which was silent before.

### Fixed

- **`confed … --json | head` panicked** with "failed printing to stdout: Broken pipe".
  confed now stops writing quietly when stdout is closed.
- **Old agent docs went unnoticed from an instance root.** `instance` commands now warn,
  naming the root's and every space's `CLAUDE.md`/`AGENTS.md` written by another
  confed, and point at `confed instance doctor --fix`.

## [0.14.1] - 2026-10-30

Verified against a live Data Center 9.5.4, in both directions, with resume after a
`kill -9`:
- moves keep page ids, the parent chain, versions, comments and inline markers,
  attachments, labels and macro ids
- the server fixes the links itself, in place and without new versions, and confed
  reports them as `links_by_server`

### Fixed

- **A background move task is read the way Data Center's own dialog reads it.** Failed
  as soon as `successful` is false, with the last message's text as the reason; done
  when successful at `percentageComplete` 100. Nothing depends on a `finished` field,
  which the server does not send. Polled at the dialog's pace.
- **The dry run's warning about the Data Center web move** still said a page not where
  it should be is exit 9. It now says what happens: confed follows the task, waits up
  to `--wait`, and stops with exit 7 for `instance resume`.
- **"The server changed N page(s) without a new version" named a page twice** when the
  page was both moved and linked.

### Added

- `--log confed::http=debug` prints each web form confed sends, field by field, with
  `atl_token` redacted, and each poll of a background task.

## [0.14.0] - 2026-10-29

### Fixed

- **A move that worked was reported as failed (exit 9).** Data Center's web move answers
  before it has moved anything, with `complete: false` and a `longTaskId`, and moves
  the pages in a background task. confed read the page back at once and saw it in its
  old space. It now follows the task through `rest/api/longtask/{id}`, then waits, up to
  `--wait` seconds (120 by default), until every moved page is in the destination. A
  task that fails is an error with its messages. A move still unfinished is exit 7, and
  `instance resume` waits again; it never asks the server to move the pages twice.
- **A resume after the source had been fetched failed with "no place for page"**, and
  left the pages tracked in both workspaces. A fetch of the source after the server has
  moved the pages records them as deleted, and that record was copied across. The
  server's listing of the destination now decides. Every row and path is worked out
  before anything is written, so a failure writes nothing.
- **Links were rewritten to pages that do not exist.** Moving pages back made confed
  point a moved page's links at a space the linked page was never in, including a link
  that was correct. Links are now judged by what exists (registered workspaces, then an
  exact title lookup on the server):
  - a link whose page does not exist is left alone, and listed in `links_broken`
  - a link that already reaches its page is not touched

  "Fixed by the server" (`links_by_server`) is claimed only when the server's copy
  really differs from confed's.
- **Pages the server changed without a new version kept their old text locally.** Data
  Center's link refactoring edits storage in place. After a move, confed now compares
  every page it touched with the server, and takes in what changed.
- **A link naming another space showed as a link to a local page of the same title.**
  It is written as that space's link now. The converter version changes, so the next
  `pull` re-renders pages whose rendering is affected; no download is needed.
- **The REST move probe named a real page in a write request.** It now asks about page 0
  on both sides; the server's error body says whether the route exists.
- **`doctor` exited 1 when it could not reach the server.** When the server is all that
  failed, it exits 5 (unreachable) or 3 (credentials), as other commands do.

### Changed

- **The Data Center web move sends the form a 9.5 browser sends:**
  - the new parent by title
  - `mode=ASYNC`
  - the session's `atl_token`, opened by viewing the page, from the start
  - `X-Requested-With`

  `targetId` is no longer sent. `X-Atlassian-Token: no-check` still goes too.

## [0.13.0] - 2026-10-29

### Changed

- **`whoami` and `doctor` no longer probe the move endpoint unasked.** The probe sends a
  move request for one of the workspace's pages, under a target that cannot exist.
  Nothing moves, but it is a write request against a real page, which in a production
  workspace is a production page. Ask for it with `--probe-move` (`whoami`, `doctor`,
  `instance doctor`); `capabilities.move_between_spaces` is present only then.
  `confed instance mv` still asks, about the page it is moving.
- **`confed mv --before/--after/--position` needs `--push`** (exit 2 without it). Order
  among siblings lives on the server and a push never carried it: the command reported
  `"pushed": true` and changed nothing. It now reorders on the server and reports
  `reordered`. On Data Center it uses the web UI's move action, as `instance mv` does,
  and warns that the order cannot be read back.
- **`confed instance mv` checks whether the server can move last**, so a server that
  cannot no longer hides a home page, an unpushed edit or a title collision: those are
  exit 7, listed with it. When it is the only problem, the result is the full plan,
  with the reason in `result.blocked`, and exit 9.

### Added

- **The Data Center web move tries the browser's way when no-check is refused.**
  Confluence's XSRF check answers a form without a valid token with a 403 "Session
  Expired" page. confed sends `X-Atlassian-Token: no-check`, then, if that is refused,
  the `atl_token` and cookie of a session it opens by viewing the page. Refused both
  ways is exit 9. Not yet confirmed on a live server.
- **A finer move probe on Data Center.** It POSTs the move form for page 0, which cannot
  move, and so finds out whether a script can get past the XSRF check:
  `move_between_spaces` gains `web_action_refused`. Before, the probe opened the move
  dialog for a real page without the header; that answered 403 whatever the form would
  have done, and once the header got through it could have run the action with no target.
- `confed doctor --offline` skips the server, and `confed instance doctor --offline`
  now asks the server nothing in any space.
- `confed instance status --short`.

### Fixed

- **`instance clone` into a root without a shared credential** left the new workspaces
  with none. Each now gets its own copy of the credential it was cloned with, stored as
  its source stores it, and the output says so.
- **The `parent_id` refusal's hint** printed an unquoted command without the space key.
  It now prints `confed instance mv "KEY:path" <parent id>`, which works as given.
- **A gateway error (HTTP 502, 503, 504) that outlasts the retries is exit 5**, a
  network problem, rather than 1.
- **The "move between spaces" check names the 403** from the web move's XSRF check.
- **Personal spaces whose owner cannot be looked up**, such as deactivated accounts, no
  longer get `@<id>` folders: they are named for the space, which carries the owner's
  display name (`@Alice-Ng`). A key that is a username already keeps it.

## [0.12.0] - 2026-10-29

### Added

- **`confed instance mv` works on Data Center through the web UI's move.** Data
  Center has no REST endpoint for moving a page (Atlassian documents
  `rest/api/content/{id}/move` for Cloud only), so 0.11.0 could not move pages there.
  When that route is missing, confed now posts the browser's "Move page" form to
  `pages/movepage.action`, which keeps page ids, history, comments and attachments, and
  moves the descendants. It is not a documented API, so:
  - the dry run says the move will go this way
  - every move is read back: a page that did not reach the destination space is exit 9,
    and one under the wrong parent is moved under the right one
  - a redirect to the login page is reported as the server not accepting this
    credential for web actions

  This has been tested against a fake server only; try it on a test page first.

### Changed

- **The move probe asks about a real page.** 0.11.0 asked to move page 0, and "no such
  page" and "no such route" are both a 404, so its answer proved nothing. It now asks to
  move a page of the workspace under a target that cannot exist, which still moves
  nothing. On Data Center it then checks that the move dialog answers for that page.
  `capabilities.move_between_spaces` gains `web_action`, and is `unknown` where there is
  no pulled page to ask about.
- **`confed instance mv --dry-run` exits 9 on a server that cannot move pages between
  spaces**, instead of printing a plan for a move that would fail. A server that might
  not be able to is a warning.
- **`confed instance adopt --dry-run --move-credentials` says what would happen to the
  credentials:** where the shared one would come from, which store it would go to,
  which `.session.db` files would be removed, and which keyring entries would be deleted
  (`result.credentials`).
- **A personal space is cloned into `@` and its owner's username.** Newer Data Center
  and Cloud key personal spaces by a long id, which made folders like
  `@ff8081817a1b2c…`. The owner is looked up; the id is used only when that fails.
  Spaces already registered keep their folder.
- **`confed instance abort` asks the server first**, and refuses a move the server has
  already made even if the journal has not recorded it.

### Fixed

- **Tables in `instance spaces` and `instance clone`/`adopt` lost their columns** with
  long keys such as personal spaces'. Columns are now as wide as their contents,
  measured in terminal cells, and padding no longer counts colour codes.
- **The design note gave the wrong answer about Data Center's move API.**
  [docs/design/07-instance-roots.md](docs/design/07-instance-roots.md) §5.1 now records
  what Atlassian documents, what a probe found, how the fallback works, and what has not
  been verified on a live server.

## [0.11.0] - 2026-10-29

### Added

- **Instance roots: one folder, one workspace per space, managed together.**
  `confed instance` (alias `confed i`) treats a directory holding a workspace per space
  of one Confluence as a unit, marked by `.confed-instance.db`. Every workspace in it
  stays an ordinary workspace and keeps working on its own. Design:
  [docs/design/07-instance-roots.md](docs/design/07-instance-roots.md).
  - `instance init [DIR] --base-url …` creates a root and authenticates once.
  - `instance adopt [DIR…]` makes an existing folder of workspaces a root. It refuses
    workspaces of different instances and names each one. `--move-credentials` checks
    the credential, stores it once in the root and removes each workspace's copy.
  - `instance spaces [--remote]` compares the cloned workspaces with the server's
    spaces: pages, dirty and conflicted pages, last fetch, what is not cloned
    (`--type`, `--status current|archived`).
  - `instance clone KEY… | --all [--exclude …]` clones the missing spaces in parallel
    with no credential of their own. A cloned space is skipped, so a second run does
    nothing; any failure is exit 8. A personal space `~alice` goes to `@alice`.
  - `instance add` and `instance remove [--delete-files]` keep the register.
    `--delete-files` refuses a workspace with local changes.
  - `instance status`, `fetch`, `pull`, `push` and `doctor` run the command in every
    space (or `--space KEY,…`). The result has one entry per space: `space_key`, `dir`,
    `ok`, `exit_code`, and the single-space `result` unchanged. The exit code is 0 when
    all succeeded, their shared code when all failed alike, and 8 otherwise. `push`
    needs `-m`, shows every space's dry run first, and asks or takes `--yes`.
    `--concurrency` caps requests across all spaces together. `doctor` also reports
    pages tracked by two workspaces, pages whose space on the server is not their
    workspace's, and unfinished moves.
  - `instance search` runs CQL across the registered spaces; each result names its
    space, directory and path.
- **`confed instance mv` moves a page tree to another space** with the server's own
  move. Page ids, versions, history, comments, inline markers, attachments and labels
  stay with the pages. Every check runs before any write, and every problem is listed
  at once (exit 7):
  - both spaces are fetched first
  - every page involved must be in sync: local edits, conflicts, unsent comments,
    attachment changes (`--push-first -m …` pushes them first)
  - titles must be free in the destination, checked on the server
    (`--on-conflict suffix`, `--title-map`)
  - home pages are refused, and a subtree holding the rules page needs `--yes`
  - permissions are checked where the server reports them, and restrictions are listed
  - inbound links in every registered space are found, and nothing may be in the way
    on disk

  `--dry-run` prints the plan. Each page's file, sidecar, state rows and cache move to
  the destination workspace without being downloaded again, and the tool-managed
  frontmatter follows. Links whose meaning a move changes are fixed on the server; only
  `ri:space-key` and `ri:content-title` change, Cyrillic titles included. Links the
  server already fixed are left to it. Each step is journaled: `instance resume`
  finishes an interrupted move, and `instance abort` undoes one before the server moved
  anything. A server that cannot move pages between spaces is exit 9; confed never
  copies and deletes instead.
- **A workspace in an instance root uses the root's credential** when it has none of
  its own. Credentials resolve flag → `CONFED_TOKEN` → the workspace's `.session.db` →
  the root's `.confed-instance-session.db` (or keyring entry) → a prompt.
- `confed whoami` reports `capabilities.move_between_spaces` and `confed doctor` has a
  "move between spaces" check. Both ask the move endpoint to move page 0, which cannot
  exist, so nothing moves.
- `CLAUDE.md`/`AGENTS.md` of a root describe its layout, `KEY:path` addressing, the
  fan-out JSON, journal and resume, and the cross-space link form
  `[Title](<base>/display/KEY/Title)`. A member's contract gains a "Part of an instance"
  section naming `confed instance mv` as the only way to move a page between spaces.
  `--no-agent-docs` is respected.

### Changed

- **`push` refuses a `parent_id:` that names a page in another space** (exit 7). The
  page goes into `skipped` and the new `cross_space`, with an `errors` entry whose hint
  names `confed instance mv`. Before, the server either refused it or moved the page out
  of the space behind confed's back.
- **`confed mv` into another space's workspace is exit 2**, and prints the equivalent
  `confed instance mv` command.
- `--space` takes several keys (repeat it, or `DOCS,ENG`) for `confed instance`
  commands; single-space commands use the last one.
- `errors` in the JSON envelope can hold several entries: one per failed space of an
  instance command. No field was added or removed, so `confed.schema` stays 1.

## [0.10.0] - 2026-10-27

### Added

- **`confed clone --from <workspace>` reuses a credential you already stored.** Each
  workspace keeps its own copy, so a second space on the same instance asked for the
  token again, and without a terminal exited 2. `--from` reads the base URL, flavor,
  auth method, user and token from another workspace — from its `.session.db` or its
  keyring entry — checks them with `whoami` before writing anything (exit 3 if the token
  has been revoked), and stores the token the way that workspace does unless
  `--credential-store` says otherwise. `--token`, `--user` and `--base-url` still win; a
  base URL, space URL or flavor that disagrees with the source is exit 2, so the token is
  never sent to another host. A token in the keyring is not read without a terminal,
  where nobody could answer a keychain dialog: the error suggests `--token` or
  `confed config --no-keychain` in the source. At a terminal, without `--from`, `clone`
  offers the credential of the one workspace beside the new one, and asks first.
- **`confed clone --all [root]` clones every space you can see**, each into
  `root/<KEY>`, one after another. It pages through the whole space list, takes the global
  spaces (`--type personal` for the others), and narrows with `--include` and `--exclude`.
  A folder that is already the space's workspace is skipped, or pulled with `--pull`; a
  space that fails is recorded and the rest still run. It ends with a line per space —
  `result.spaces[]` under `--json`, with `key`, `dir`, `status`, `pages` and `error` —
  and exits 8 if any space failed. Interrupted, it leaves finished spaces alone, and the
  same command with `--pull` resumes.

### Fixed

- **`confed -C <dir> clone <space> <directory>` ignored `-C`.** The two shared a name
  inside the argument parser, so the target directory replaced the working directory.
  `-C` is now honoured, and `DIRECTORY` is relative to it.
- **`confed clone <space URL>` asked for the base URL, or without a terminal failed for
  the lack of one,** although the URL carries it. The URL is now read first.

## [0.9.2] - 2026-10-06

### Fixed

Four faults in 0.9.1's handling of attachments, the first two new in that release:

- **Pages that swapped titles, or took over one another's, could end up holding each
  other's attachment of the same name** — with no warning, and with the next `push`
  ready to upload each file over the other page's. Neither page's sidecar can follow it
  in that case, and 0.9.1 took whatever it found at the new path for the page's own
  copy. A page whose sidecar cannot follow it now has all its attachments fetched
  again, over whatever is there.
- **A pull that stopped part-way — an error on a later page, or an interrupt — could
  leave a renamed page at its new path without its attachments**, which the next `push`
  read as their deletion, and `push --allow-delete` would have carried out. A renamed
  page is now finished before the next one is started: its sidecar is moved ahead of
  it, its attachments are seen to, and the file at its old path is removed, in that
  order.
- **`pull --force` or `--reset` could delete a file that was never an attachment's
  copy**, in a workspace last synced by 0.9.0 or older that held an attachment named
  like a path (`../Other.md`) or like one of confed's own sidecar files (`comments.md`).
  Dropping such an entry no longer touches the file its name leads to.
- An attachment whose name starts with a dot was pulled and then planned for deletion by
  the next `push`, as if it had been removed locally.

Also:

- **A page renamed on the server lost the unsent comment drafts and queued resolves in
  its `comments.md`.** The sidecar now moves before anything is written to the new one.
- The warning for a file `pull` will not overwrite said the server had "a newer
  version" even when it was the local file that had changed. It now says what is known:
  the server's version has not been downloaded here, and the file here is not a copy
  confed downloaded.
- Replacing a page's stored attachment list is one transaction, so an interruption
  cannot leave confed without its record of which copies are its own.

## [0.9.1] - 2026-10-06

### Fixed

- **A file attached to a page in Confluence never reached the workspace unless the page
  changed too** — and neither did a file uploaded while writing a comment, which
  Confluence stores as an attachment of the page. An attachment has a version of its own,
  like a comment: attaching one leaves the page's version where it was, and confed
  listed a page's attachments only when that version moved. Such files were missing from
  the sidecar, from `confed.attachments` in the frontmatter and from `attach --list`;
  `pull`, `pull --page <id>` and `pull --force --page <id>` all answered `updated: []`
  and `attachments_downloaded: 0`, and said nothing. On Data Center a push made it
  permanent, since the push takes the page's new version itself. Now:
  - Every `fetch` (so every `pull`) asks the server which pages had a file attached or
    replaced since its last check — one more CQL search, by age on the server's own
    clock — and lists those pages' attachments again. `fetch` reports them as
    `attachments_refreshed` and `attachments_changed`.
  - A page that is named has its attachments listed whatever the search says: `pull
    <page>`, `pull --page`, `--label`, `--cql`, `fetch --page`, and every page in scope
    under `pull --force` or `--reset`. This is also what picks up an attachment
    **deleted** on the server, which no search can return.
  - `push` lists the attachments of every page it wrote to.
  - `pull` brings the sidecar of every page in scope in line, not only of the pages it
    rewrote: new files and new versions are downloaded, and `confed.attachments` in the
    frontmatter is rewritten — that block and nothing else, so the page does not become
    modified. Such a page is listed under `updated` with `"ops": ["attachments"]` (or
    `["attachments", "comments"]`) and equal versions; a `--dry-run` says so too.
  - If the search fails, the fetch still succeeds and warns that attachments of
    unchanged pages may be out of date; the next check covers the gap.
  - The first fetch after upgrading lists every page's attachments once, which is what
    brings in files attached before the upgrade, however long ago.
- **An attachment deleted on the server stayed in the workspace for good**: its entry in
  the frontmatter, its row in `attach --list`, and its file in the sidecar. The stored
  list is now replaced by what the server lists rather than only added to; the entry
  goes, and `pull` removes the local copy and counts it in `attachments_removed`. Until
  that pull, `push` reports the copy as skipped instead of uploading it back.
- A fetch that could not list a page's attachments recorded nothing and reported
  nothing. The page is now listed under `failed`, what the workspace has is kept, and
  the next fetch asks again.
- **`push --allow-delete` could delete an attachment nobody had removed.** An attachment
  a fetch had listed and no pull had downloaded yet was missing from the sidecar, which
  read as "deleted locally". Only a file whose current version was downloaded here, and
  is gone since, is a deletion; `attach --rm` on one that was never pulled is refused
  (exit 7) with the instruction to pull first.
- `pull` overwrote an attachment you had edited locally whenever its page changed on the
  server, and downloaded again one you had removed in order to delete it. A file in the
  sidecar that is not the copy confed wrote is local work: a plain pull keeps it and
  warns when the server has a newer version or has deleted the attachment. `pull
  --force` takes the server's side, and `pull --reset` restores what was changed or
  removed, as before.
- An attachment that failed to download ended the pull with an error after its page had
  been written, and was not asked for again until the page next changed. It is now a
  warning, the rest of the pull stands, and the next pull retries it.
- A file attached from here was not listed in the page's frontmatter until the page was
  next pulled; `push` now lists it straight away.
- An attachment deleted on the server and attached again under the same name stopped the
  fetch with a database error.
- A page renamed on the server had all its attachments downloaded again; they now move
  with the sidecar.
- An attachment whose name could not be a file in the sidecar — one containing a path
  separator, or called `comments.md` or `storage.xml` — was written wherever that name
  led. It is now left out, with a log line saying so.

### Changed

- `pull` no longer downloads the unchanged attachments of a page again each time the
  page is edited on the server.
- `confed.attachments` in the frontmatter gives a `sha256` only for a file that is in the
  sidecar at the server's current version. An entry without one is a file the next pull
  downloads.

### Added

- `pull` warns when a comment shows or links a file that is not among its page's
  attachments — `comment <id> references <file>, which is not among the page's
  attachments` — for the pages it changed or was pointed at.
- `pull` reports `attachments_removed`; `fetch` reports `attachments_refreshed`,
  `attachments_changed` and, when the search failed, `attachment_check_failed`.
- The agent guide says that attachments go stale on their own, and how to check.

## [0.9.0] - 2026-10-06

### Added

- **Rules for agents, kept on a Confluence page.** `confed config --set rules_page_id
  <page id or path>` names a page of the space, and confed copies its content to the top
  of `CLAUDE.md` and `AGENTS.md`, above the generated contract — so Claude Code and Codex
  both start every session in the workspace with the team's own rules. The copy is the
  page as last synced with the server, never an unpushed edit; `pull` and `push` refresh
  it when the page moves and say so in their warnings, so an agent already at work knows
  to read the file again. `confed config --unset rules_page_id` takes the rules out, and
  `confed doctor` has an "agent rules" check that `--fix` repairs.
- **A page picker.** `confed config --set rules_page_id` with no value opens the page
  tree with a preview and a search box: type to narrow the list to the pages whose title
  contains every word, `Enter` to choose, `Esc` to clear the search or cancel. It needs
  a terminal; without one the command exits 2 and asks for the page id.

### Changed

- `confed config --set <key>` with no value is now reported as "needs a value" by confed
  (exit 2, as before) rather than by the argument parser.
- For crate users: `confed_cli::main` takes a `confed_cli::Views` — the TUI's two entry
  points, `confed_tui::run` and the new `confed_tui::pick_page` — instead of a single
  function, and `agent_docs::write` takes the rules to put at the top.
## [0.8.2] - 2026-10-06

### Fixed

- **A comment added or edited in Confluence never reached the workspace unless its page
  changed too.** A comment has a version of its own: adding or editing one leaves the
  page's version where it was, and confed decided what to re-read from page versions
  alone. `pull`, `pull --page <id>` and `pull --force --page <id>` all answered
  `updated: []`, rewrote `comments.md` with the old text, and said nothing. Inline
  comments had the same problem. Now:
  - Every `fetch` (so every `pull`) asks the server which pages were commented on since
    its last check — one CQL search, by age on the server's own clock — and reads those
    pages' comments again, without their bodies. `fetch` reports them as
    `comments_refreshed` and `comments_changed`.
  - A page that is named has its comments read whatever the search says: `pull <page>`,
    `pull --page`, `--label`, `--cql`, `fetch --page`, and every page in scope under
    `pull --force` or `--reset`. This is also what picks up a comment **deleted** on the
    server, which no search can return — and a thread resolved there, should the server
    not count that as an edit.
  - `pull` lists a page whose comments changed and nothing else under `updated`, with
    `"ops": ["comments"]` and equal versions; a `--dry-run` says so too. `comments.md`
    is written only when its content differs, so its timestamp means something, and it
    is cleared when a page's last comment is deleted.
  - If the search fails, the fetch still succeeds and warns that comments of unchanged
    pages may be out of date; the next check covers the gap.
  - The first fetch after upgrading reads every page's comments once: nothing says how
    old the ones in an existing workspace are.
- A fetch that could not read a page's comments recorded the page as having none. The
  comments already in the workspace are now kept, the page is listed under `failed`, and
  the next fetch asks again.
- **A page whose new version could not be fetched was written with its old text under
  the new version number** — or, for a new page, as an empty file — and stayed that way:
  once the body did arrive, the versions already matched, so nothing rewrote the file,
  and a push from it would have been based on the old text. `pull` now leaves such a
  page as it is (`behind`, or not yet created) until its body is here.
- `pull` dropped a resolve queued in `comments.md` (`<!-- confed:resolve id=… -->`), and
  so did queueing another draft with `comment add` or `comment reply`. A queued resolve
  now stays until it is pushed, or until the thread is resolved or gone on the server.
- `pull --reset` left the drafts in a `comments.md` whose page has no comments on the
  server.
- An inline comment whose text ends its paragraph was written to `comments.md` with its
  marker broken across two lines, which hid the comment from everything that reads the
  file back. A line break in a marker value is now written as `\n`; such sidecars are
  rewritten by the next pull, which lists their pages under `updated` once.
- A reply whose parent comment is missing from the server's listing was shown in
  `comments.md` without its own replies.
- A fetch still owed for a page that has since been deleted was retried, and failed, on
  every fetch from then on.
- `pull` now names each page it could not fetch, as a warning, instead of only logging
  that there were some.

### Added

- `confed comment list <page> --refresh` reads the page's comments from the server
  first, updates `comments.md` and the marks in the page to match, and reports
  `refreshed` and `changed`.
- `comment list` reports `checked_at`: when confed last asked the server about comment
  changes. The comments it lists are the local copy as of then.
- The agent guide says that comments go stale on their own, and how to re-read them.

## [0.8.1] - 2026-10-05

### Fixed

- On Windows, a workspace lock left by a confed run that crashed or was killed was
  never reclaimed: confed could not tell whether the process that wrote it was still
  running, assumed it was, and refused every command until `.confed.lock` was deleted
  by hand. It now asks Windows whether that process is alive, as it already did on
  Linux and macOS.

## [0.8.0] - 2026-10-05

### Changed

- The workspace is split into crates named for what they are. Nothing changes for
  people using the `confed` command; the library crates are reorganized:

  | Crate | What it is | Was |
  |---|---|---|
  | `confed` | the app: the binary, wiring the pieces together | the binary, with the CLI and the TUI inside |
  | `confed-cli` | the commands and their human/JSON output | part of `confed` |
  | `confed-tui` | the interactive terminal views | part of `confed` |
  | `confed-core` | the sync engine | unchanged |
  | `confed-converter` | Confluence storage ⇄ Markdown | `confed-convert` |
  | `confed-api` | the client contract, shared types, HTTP, REST v1 formats, test mock | also held both clients |
  | `confed-dc` | the Data Center client | part of `confed-api` |
  | `confed-cloud` | the Cloud client | part of `confed-api` |

  The sync engine depends only on the client contract; the CLI picks the client. `-v`
  and `-vv` now enable logs for every confed crate.

## [0.7.5] - 2026-10-05

### Fixed

- The converter's tests failed on Windows: a CRLF checkout shifted the byte offsets the
  block-map snapshots record. Text files are now checked out with LF everywhere
  (`.gitattributes`).
- `confed` could not be published to crates.io: it compiled in the repository's
  changelog from outside its own directory, which a published package does not
  contain. The crate now carries its own copy, kept identical by a test.

### Added

- crates.io metadata for all four crates (keywords, categories, READMEs), the
  `LICENSE-MIT` and `LICENSE-APACHE` files, and a release workflow that publishes to
  crates.io from a version tag through trusted publishing once it is switched on.

## [0.7.4] - 2026-10-05

### Security

- `quick-xml`, which parses every page body confed receives, is upgraded from 0.38 to
  0.41, fixing two denial-of-service advisories: unbounded allocation on namespace
  declarations (RUSTSEC-2026-0195) and quadratic time on duplicate attribute checks
  (RUSTSEC-2026-0194).
- The Markdown parser no longer pulls in syntax highlighting or its own command-line
  tool, neither of which confed uses. That removes `time` (stack-exhaustion
  denial of service, RUSTSEC-2026-0009) and the unmaintained `bincode` and `yaml-rust`
  from the build, along with 19 other crates.

## [0.7.3] - 2026-10-05

### Fixed

- confed no longer built on its minimum supported Rust, 1.85: newer releases of several
  dependencies (`darling`, `globset`, the ICU crates, `instability`, `idna_adapter`)
  need 1.86–1.88, and `wiremock` 0.6.5, a test dependency, uses newer syntax without
  saying so. Dependencies are resolved again to versions that support 1.85.
- The workspace uses Cargo's version-aware resolver (`resolver = "3"`), so a future
  `cargo update` keeps to the declared minimum on its own; `wiremock` is held below 0.6.5,
  which the resolver cannot know about.

## [0.7.2] - 2026-10-05

### Fixed

- The build failed under Rust 1.99's clippy (`manual_slice_fill` in the TUI's conflict
  view), which CI runs with warnings denied.

### Changed

- The README says what confed does and why, with the Cloud / Data Center coverage, how
  sync works, and what it offers AI agents.

## [0.7.1] - 2026-10-02

### Fixed

- **Page links were written as `ri:content-id`, which Data Center does not resolve**
  — every Markdown link to a workspace page posted from a comment showed as "Broken
  link", and any regenerated paragraph of a page would have done the same. On Data
  Center confed now writes `<ri:page ri:content-title="…"/>` with the page's current
  title on the server (not its file name, which can be truncated or sanitized), adds
  the link text only when it differs from the title, and adds `ri:space-key` only for
  another space. Cloud keeps `ri:content-id`.
- Data Center page links read from storage are now relative `.md` links to the local
  file; they used to be absolute `…/display/KEY/Title` URLs. Such a URL — another
  space's page, say — is written back as a page link (`ri:space-key` +
  `ri:content-title`) rather than a hard-coded `<a href>`. The converter version is
  bumped, so untouched pages re-render on the next pull.

### Added

- `confed push --dry-run --show-storage` shows the storage each page body and each
  queued comment would be sent as (`storage[]` in `--json`), built exactly as the push
  builds it.

## [0.7.0] - 2026-10-02

### Fixed

- **`comment add --anchor` could lose the draft and report success.** Text inside a
  ```` ```confluence ```` block (a raw table, a macro) cannot carry a body mark — since
  0.4.1 confed never writes one into a fence — so the mark was dropped on write while
  the command answered as if it were queued. confed now checks the mark is in the file
  after writing it; when it is not, or cannot be (text that reads differently in the
  Markdown, a multi-line comment, which a one-line mark used to squash), the draft goes
  to `comments.md`, and the result says `"written_to": "sidecar"` with the reason.
- Data Center answered 500 to creating an inline comment (or reply) whose body has a
  mention or page link (`<ac:link>`). confed now creates it with those replaced by
  their text and puts the real body right after through the content API: one push,
  one comment, links and mentions intact, one notification. If the second step fails,
  the comment is kept and the warning names `confed comment edit <id>`.
- An error with an empty response body read as a dangling `…comments: `; it now says
  the server sent no body. Error bodies are logged at debug, request bodies (never
  credentials) at trace (`--log confed=trace`).

### Added

- Mentions in Markdown: `[@Name](user:<userkey>)`, or `user:account-id=…` on Cloud,
  `user:username=…`, become real mentions — in pages and in comments.
- Comment bodies are converted in their page's context, so mentions of known people
  (`[@Name](<profile url>)`) and page links (`[Title](Other.md)`) work in comments as
  they do in pages.
- `confed user search <name> [--limit N] --json`: people with their `username`,
  `userkey`, `account_id` and the `mention` to paste.
- The agent guide covers: drafts that fall back to the sidecar, checking every draft in
  `push --dry-run`, scoped pushes versus plain `push` in a shared workspace, the lock
  (wait and retry; confed clears a dead process's lock), mentions and page links, and
  Data Center's two-step create.

## [0.6.5] - 2026-10-02

### Fixed

- `push --dry-run` listed comment drafts on a page the last fetch found deleted as
  ordinary pending work, exit 0. It now reports them under `failed` with the message
  the real push gives, and exits 8.
- `pull` deleted a page that was gone from the server together with its unsent
  comment drafts, without a word — right after the push had pointed there. Unsent
  comment work now counts as local work: pull keeps such a page and refuses, saying
  how many drafts it has and that `confed pull --force` drops them. With `--force` (or
  `--reset`) the page is listed under `discarded`, as a deleted page with local edits
  now is too. The push's message says the same.
- Removing a page's last child (by `pull` or `rm`) left its empty folder behind;
  folders a removal empties are now removed too, up to the workspace root.

## [0.6.4] - 2026-10-02

### Fixed

- **`comment add/reply/resolve --push` pushed the whole workspace**, as `rm --push`
  did before 0.6.3: every edited page and every other page's comment drafts went out
  with the comment. They now send only the comment work of the pages they name — no
  page bodies, no attachments, nothing from other pages. The other `--push` shortcuts
  (`attach`, `new`, `mv`, `rm`) and the TUI were checked and already push only what
  they name.
- A comment swept up from another page was listed with `kind: null` as if it were on
  the page asked about; comment details now come from the comment's own page and
  include its `page_id`.
- `confed log <page>` answered 404 for every page on Data Center 9.5.4, which has no
  `rest/api/content/{id}/version`. confed now falls back to the experimental history
  endpoint and then to reading each version through the content endpoint, so a 404
  means only that the page does not exist — and `log` says so in those words.

## [0.6.3] - 2026-10-02

### Fixed

- **`rm --push` pushed the whole workspace.** It ran an unscoped push with deletions
  allowed: besides deleting the pages named, it uploaded every other edited page and
  deleted on the server any other page whose file was missing locally. It now pushes
  the pages named and nothing else.
- `rm --push` reported `server_deleted: false` for a page it had just deleted; it now
  says what the push did.
- Comment drafts on a page file the workspace no longer tracks (removed with
  `confed rm`, then the file put back) were left out of the push without a word,
  though the dry run listed them. They are now reported under `failed` — "the page
  no longer exists on the server", or "not tracked … `confed pull` picks the page up
  again" — the drafts stay, and the push exits 8.

### Added

- `confed rm --dry-run`: what would be removed, and deleted on the server with
  `--push`, without changing anything.
- A page id the workspace does not track still works where the server or the
  history can answer: `confed log <id>`, `confed log --local <id>`, and `confed
  comment list <id>`, which then reads the comments from the server and says so.

## [0.6.2] - 2026-10-02

### Fixed

- A reply to a reply in an inline thread showed up under the thread's first comment,
  with nothing saying why. Inline threads are one level deep — Data Center's web UI
  does the same — so confed now posts such a reply to the thread's root on purpose,
  and says so. Page-comment threads keep nesting.
- `comment reply --push` reported nothing about what it posted. It now returns
  `posted` (the ids), `replies` (`id`, `reply_to` as asked, `parent` as posted,
  `kind`) and the push's comment results, and prints each reply with its parent.

## [0.6.1] - 2026-10-02

### Fixed

- Pushing comment work for a page that was deleted on the server failed with exit 1,
  the server's raw `400 content.doesnt.exist` and `result: null`. confed now checks the
  page first: that page is reported under `failed` — "the page no longer exists on the
  server (deleted?); its comment drafts are kept — run `confed pull`" — the drafts
  stay, comments on other pages still go out, and the push exits 8. `comment add/
  reply/resolve --push` report it the same way. A `content.doesnt.exist` answer is
  now a not-found (exit 6) wherever it comes from.
- `comment list` on a page the last fetch found deleted warns that these are the
  comments confed last saw, not live ones.
- A mistyped page path got no suggestion when the typo was two swapped letters
  (`Tset.md`); a swap now counts as one edit, so `did you mean` finds `Test.md`.
- Replies in an inline thread were listed with an empty anchor marked `orphaned:
  true`. A reply has no anchor of its own; it is now listed without one, and the
  re-anchoring pass no longer touches replies.
- `doctor` said the token was in `.session.db` "because no OS keyring was
  available" while reporting a keyring as available. When a keyring is there, the
  file store was a choice, and `doctor` says so (with how to move to the keyring).
- The stale-guide warning read "written by confed an earlier confed".
- `comment rm` reports the replies deleted with each thread, as `replies_deleted`.

## [0.6.0] - 2026-10-02

### Added

- `confed comment edit <id> -m "…"` and `confed comment rm <id>…` change and delete
  posted comments on the server at once (rm asks first when interactive; `--yes`
  skips it; replies go with their thread). On Data Center both use the public REST
  v1 content endpoint.
- `confed comment reply` and `confed comment resolve` take several ids, and
  `confed comment resolve --all <page>` resolves every open thread on a page — on
  Data Center every open inline thread, listing page comments as skipped.
- A push reports `replies_added` and `comments_resolved` next to `comments_added`,
  and prints each one. **Changed:** `comments_added` now holds new threads only;
  replies moved to `replies_added`.
- `comment list --json` gives every comment `thread_resolved`, and a reply's
  `resolved` is now its thread's status: a reply has none of its own, and showing
  `false` in a resolved thread read as "still open". It also lists `orphan_markers`:
  inline markers in the page that no comment claims, such as those deleted comments
  leave behind on Data Center. `confed doctor` warns about them.
- Every command run in a workspace warns — in `--json`, in `warnings` — when
  `CLAUDE.md`/`AGENTS.md` were written by another confed, naming `confed doctor
  --fix`, which regenerates them. An upgrade no longer leaves an agent following an
  old guide unawares.
- The agent guide now documents comments in full: reading them, every `comment`
  command, the sidecar draft forms, the push report, the exit codes, the Data Center
  specifics, and how inline marks read — including that a comment on a paragraph's
  first word is written one character in (`Ф<!--c …-->раза 2.` is a comment on
  `Фраза 2.`) and must not be "fixed".

### Changed

- Page arguments are relative to the current directory, like git's: `confed comment
  add Test.md …` from `Handbook 1/` finds `Handbook 1/Test.md`. A path that names
  nothing there is still read from the workspace root, so existing scripts keep
  working, and globs are relative to the current directory. A miss says where it
  looked and suggests the closest page. This covers every command that takes a page
  or a path scope (`comment`, `attach`, `log`, `open`, `rm`, `mv`, `new`, `resolve`,
  `diff`, `push`, `pull`, `export`).

### Fixed

- Two comments on the same text produced crossed marks
  (`<!--c A--><!--c B-->text<!--/c A--><!--/c B-->`); they now nest, as in storage.
- The `--anchor` help and the docs said a Data Center inline comment always adds a
  page version. 9.5.4 wraps the marker in place, without one; confed handles both.

## [0.5.1] - 2026-10-02

### Fixed

- `push --dry-run` named the wrong text for an inline comment on the start of a
  paragraph: `add inline comment on "раза 2."` for `--anchor "Фраза 2."`. In the file
  the mark has to sit one character in (`Ф<!--c new t-->раза 2.<!--/c new-->`),
  because a line that starts with `<!--` is an HTML block to every Markdown renderer.
  Push already posted the whole `Фраза 2.`; the dry run read the mark literally. Both
  now go through one function, so what the dry run promises is what is posted.
- A comment draft in `comments.md` was listed by the dry run as `add comment (N chars)`
  even when it was inline. It now reads `add inline comment on "…", occurrence N
  (comments.md)`, and a reply `reply to <id>`. They were always posted as such.
- `status` showed an empty `path` for a page that is new on the server (`remote_new`);
  it now shows the file `pull` will write.
- `pull` reported a page deleted on the server before it was ever pulled as
  `deleted` with an empty path. There was never a file, so it is no longer reported.

## [0.5.0] - 2026-10-02

### Added

- Inline comments on Confluence Data Center: `confed comment add <page> --anchor
  "text" -m "…"`, `<!--c new …-->` marks in the page body and `confed:new anchor="…"`
  in `comments.md` now post there too, instead of exiting 9. So do replies to an
  inline thread (`reply-to=…`) and `confed:resolve` / `confed comment resolve` on one.
  Data Center's public API cannot do any of this, so confed uses the undocumented
  plugin API the page view itself calls (`rest/inlinecomments/1.0`), with request
  shapes taken from captures of DC 9.5.4, kept as test fixtures. It may change in any
  Data Center release: on a major other than 9 confed warns before the first call, and
  a server that answers 404/405 is reported as unsupported (exit 9) naming the step
  that failed. Footer comments still cannot be resolved on Data Center (exit 9).
- Creating an inline comment on Data Center saves a new page version. confed adopts
  it when the new comment's marker is the only change: the base, the file's
  `confed.version` and the body move to it, so the page stays `unchanged` and the next
  push neither conflicts nor drops the marker. If somebody else edited the page too,
  it is left for `pull` to merge.
- The selection an inline comment is created with is computed from the page's
  current storage, the way Confluence extracts text: entities decoded, `&nbsp;` kept as
  a non-breaking space (a typed space matches it, and the page's own character is
  sent), macro parameters and code excluded, no match across paragraphs or table
  cells. `--occurrence N` picks among repeats. Before anything is written or sent, an
  anchor that is not on the page exits 6, and one that appears more than once without
  `--occurrence` exits 2, listing where. A draft on a paragraph with edits the server
  does not have stops the push with exit 7, rather than being refused by the server.
- `comment add --push --json` reports what was created: `result.comments[]` with
  `id`, `kind`, `anchor` and Confluence's `marker_ref`.
- `whoami` shows the server's version (`server_version` in `--json`; Data Center
  only).
- `occurrence=N` on a `confed:new anchor="…"` sidecar draft, written by `comment add
  --sidecar --occurrence N`; it used to be lost.

### Fixed

- A draft in `comments.md` stayed there after it was posted, as did a
  `confed:resolve` request, so the next push posted the comment again. Each one now
  leaves the sidecar as soon as the server has it.
- A body draft for text at the start of a paragraph is written one character in
  (`W<!--c new …-->elcome`, because a line starting with `<!--` would be an HTML
  block). Push used to post the comment on `elcome`; it now covers `Welcome`.
- An inline comment's `--anchor` that was not on the page exited 7; it now exits 6
  (not found), and an ambiguous one exits 2 (say which), as for other commands.

## [0.4.1] - 2026-10-02

### Fixed

- `pull --reset` now leaves pages with inline comments clean. A comment whose
  marker sits in a block kept as raw storage (a ```` ```confluence ```` fence)
  is not shown in the body, but the fallback that places a comment by its text
  went looking for it anyway, found it in the raw XML, and wrote the mark
  there, sometimes in the middle of a word or a tag
  (`</a<!--/c 1-->c:inline-comment-marker>`). Inside a fence a mark is content,
  not a layer, so the page read as modified after every reset and a push would
  have uploaded invalid markup. Marks are now never written inside a fenced
  block, a code span or an HTML tag. The text fallback places a mark only where
  the comment's text sits verbatim: a fuzzy match has no reliable end, so a
  comment found only that way stays in the sidecar. A mark edge that falls on a
  line break is pulled back to its text, so it can no longer be pushed into the
  opening backticks of a fence that follows.
- `confed diff` and the TUI's diff pane no longer show open inline comments as
  changes. They compared the base, rendered *with* its marks, against the file
  body read *without* them, so every commented page showed a diff that `status`
  did not report. Both sides are compared without marks now, through one shared
  function. `diff --storage` also feeds push's patcher the marked body, as push
  does.
- The converter version is bumped, so pages left untouched re-render on the next
  pull. Pages already reported as modified because of a stray mark need one
  `confed pull --reset` (or `pull --force` on those pages).

## [0.4.0] - 2026-09-07

### Added

- `confed log` with no page now shows recent activity across the space this
  directory is bound to, instead of failing with "the following required
  arguments were not provided: <PAGE>". You rarely know which page a colleague
  touched — that is the thing you are running `log` to find out. It lists the
  most recently changed pages first with their version, author, timestamp and,
  for pages you have pulled, the file to edit. The ordering is the server's
  (`space = "KEY" and type = page order by lastmodified desc` through CQL), so
  `--limit` really is the N most recent and the whole view costs one request on
  a space of any size. `log --local` with no page widens the same way, over
  confed's own sync log, each entry naming its page.
- `log --local` no longer wakes the OS keyring. It answers from `.state.db`, so
  it now runs on the offline path alongside `status` and `diff` — useful when
  the credential store is locked, or there is no network.

### Changed

- CQL search asks the server to expand `content.version,content.space`, so a
  search result carries the version, author and last-modified time it used to
  drop. `confed search --json` is unchanged; the extra fields surface through
  `confed log`.

## [0.3.0] - 2026-09-04

### Fixed

- `push` no longer uploads confed's own partial downloads. A `pull` that died
  mid-stream left a `*.confed-part` file in the page's sidecar directory, and the
  next `push` treated it as a new attachment and uploaded it — 56 MB of scratch
  next to the complete file it was a partial copy of. The filter lives in the
  attachment scanner rather than the uploader, so `push --dry-run` does not offer
  one either. Three further defences: a failed download now deletes its own
  scratch file, partials are written as hidden `.<name>.confed-part` so a dotfile
  rule catches them too, and `pull` sweeps stale ones out of the sidecar.
- `attach --rm` no longer reports a removal it did not make. It deleted the local
  file, exited 0 with `{"removed": "<file>"}`, ignored `--push` entirely, and left
  the attachment on the server with no way to get rid of it through confed. It now
  deletes on the server with `--push`, and without it says the deletion is staged
  for `push --allow-delete`; either way `removed_on_server` and `staged` say which
  happened. Removing a name that is neither in the sidecar nor on the page is exit
  6 rather than a silent success. `--rm --push` cannot delete the page itself.
- `push --dry-run` reports the attachment work it would do. It listed only page
  bodies, so an upload arrived with no warning from the preview that was supposed
  to show it. The dry run and the real push now run off the same plan.
- An attachment deletion skipped for want of `--allow-delete` is reported under
  `result.skipped`, with the flag to pass. It was a `tracing::debug` line nobody
  would see.

### Added

- `attach --list --remote` asks the server. Plain `--list` reads local state, and
  now says so: the JSON carries `result.source` (`cache` or `server`) and
  `last_fetch_at`, and the human output names the last fetch. A stale listing that
  read as authoritative is what hid the `--rm` bug above.
- `push` reports attachments in its human output (`uploaded` and `unlinked` lines,
  and a count in the summary) instead of saying "Nothing to push." after uploading
  a file.
- `result.attachments_deleted` on `push`, alongside `attachments_uploaded`. A dry
  run also reports `result.comments_pending`.

## [0.2.0] - 2026-08-30

### Changed

- Confluence markup is now laid out across indented lines instead of the single
  line the API returns — both in each page's `.<page>/storage.xml` sidecar and
  inside ```` ```confluence ```` fences in the Markdown, where it is meant to be
  edited. A newline is only ever added between two block-level elements inside a
  container that lays its children out as blocks (`ac:structured-macro`,
  `ac:rich-text-body`, `ac:layout*`, `ac:task*`, tables, lists, `div`,
  `blockquote`). A paragraph, a heading, an `ac:link`, an `ac:parameter`, a table
  cell holding inline markup, a CDATA body: all keep their exact bytes, because a
  newline between two inline elements would become a rendered space. A fence you
  do not edit still goes back to Confluence byte-for-byte, because push copies
  the original storage for unchanged blocks; one you edit goes up as the fence
  reads.
- The converter version bumped to 4, so the next `pull` re-renders pages already
  in a workspace rather than waiting for each to change on the server.

## [0.1.0] - 2026-08-30

First release. Both API clients, the converter, the sync engine, the command set
and the TUI are implemented and covered end to end against a mock server in both
Confluence flavors.

### Added

- Confluence Cloud (REST v2) and Data Center (REST v1) clients behind one
  `ConfluenceClient` trait, with capability reporting so flavor gaps surface as
  exit code 9 instead of confusing failures.
- Shared HTTP stack: exponential backoff with jitter, `Retry-After` support,
  adaptive pacing that tightens on 429, and a bounded request pool.
- Storage-format ⇄ Markdown conversion with block-level patching: only the
  blocks you edited are regenerated, and unmodelled macros round-trip byte for
  byte inside ```` ```confluence ```` fences. Tables are laid out with aligned
  columns, and mentions render as named profile links.
- Sync engine with `fetch`, `pull` and `push` over a three-snapshot model
  (base, local, remote), three-way merge with git-style conflict markers, and
  optimistic version checks that refuse stale writes. `pull --reset` puts every
  tracked page back to the server's state, and page bodies are cached by version
  in `.pages.db` so a re-pull does not re-download them.
- Commands: `init`, `clone`, `fetch`, `pull`, `push`, `status`, `diff`,
  `resolve`, `new`, `mv`, `rm`, `attach`, `comment`, `log`, `open`, `search`,
  `spaces`, `whoami`, `config`, `doctor`, `export`, `mkdocs`, `version`,
  `completion`, and a full-screen `tui`.
- `confed version`, which reports the binary version, the JSON envelope schema
  and the `.state.db` schema. `--changelog` prints the release notes for the
  running build, and `--changelog --since <version>` prints everything an
  upgrade from that version brought.
- Each page's Confluence markup is kept in its sidecar (`.<page>/storage.xml`),
  so `diff --conf-format` shows exactly what a push would upload.
- Comment sidecars (`.<page>/comments.md`) with drafts, replies and resolution
  requests, plus inline-comment re-anchoring that flags anchors it cannot place
  rather than attaching them to the wrong text.
- Inline comments shown in the page body as marks (`<!--c ID preview-->…<!--/c ID-->`),
  placed from the server's own markers and stripped before anything is hashed,
  diffed, merged or uploaded. Wrap text with `<!--c new Your comment-->…<!--/c new-->`
  and `push` creates the comment at that occurrence (Cloud). `status` counts comment
  drafts and orphaned comments; `comment add --anchor` writes a body mark, with
  `--occurrence` for repeated text; `config --set comments.marks full|ids|off`.
- Editing a paragraph that carries an inline comment no longer orphans the
  thread: push writes the marker back into the regenerated block, and after
  posting an inline comment the base body is refreshed so a later push cannot
  copy stale bytes over the marker the server added.
- Generated `CLAUDE.md` and `AGENTS.md` agent contracts, stamped with the confed
  version that wrote them and telling an agent to read
  `confed version --changelog --since <that version>` when the binary has moved
  on; `confed doctor` reports the drift and `--fix` rewrites them.
- A versioned JSON envelope on every command, a documented exit-code table, and
  progress on `fetch`, `pull` and `push` that appears only when someone is
  watching (`--silent` turns it off).
- `confed mkdocs` generates an MkDocs site over the pulled Markdown, with
  attachment links mapped back to Confluence.
- Credentials in the OS keyring where available, falling back to a `0600`
  SQLite file, with secrets that cannot be printed. `confed config
  --no-keychain` / `--force-keychain` moves the credential between the two.

[Unreleased]: https://github.com/hxmn/confed/compare/v0.26.0...HEAD
[0.26.0]: https://github.com/hxmn/confed/compare/v0.25.0...v0.26.0
[0.25.0]: https://github.com/hxmn/confed/compare/v0.24.5...v0.25.0
[0.24.5]: https://github.com/hxmn/confed/compare/v0.24.4...v0.24.5
[0.24.4]: https://github.com/hxmn/confed/compare/v0.24.3...v0.24.4
[0.24.3]: https://github.com/hxmn/confed/compare/v0.24.2...v0.24.3
[0.24.2]: https://github.com/hxmn/confed/compare/v0.24.1...v0.24.2
[0.24.1]: https://github.com/hxmn/confed/compare/v0.24.0...v0.24.1
[0.24.0]: https://github.com/hxmn/confed/compare/v0.23.0...v0.24.0
[0.23.0]: https://github.com/hxmn/confed/compare/v0.22.0...v0.23.0
[0.22.0]: https://github.com/hxmn/confed/compare/v0.21.1...v0.22.0
[0.21.1]: https://github.com/hxmn/confed/compare/v0.21.0...v0.21.1
[0.21.0]: https://github.com/hxmn/confed/compare/v0.20.1...v0.21.0
[0.20.1]: https://github.com/hxmn/confed/compare/v0.20.0...v0.20.1
[0.20.0]: https://github.com/hxmn/confed/compare/v0.19.0...v0.20.0
[0.19.0]: https://github.com/hxmn/confed/compare/v0.18.0...v0.19.0
[0.18.0]: https://github.com/hxmn/confed/compare/v0.17.1...v0.18.0
[0.17.1]: https://github.com/hxmn/confed/compare/v0.17.0...v0.17.1
[0.17.0]: https://github.com/hxmn/confed/compare/v0.16.0...v0.17.0
[0.16.0]: https://github.com/hxmn/confed/compare/v0.15.0...v0.16.0
[0.15.0]: https://github.com/hxmn/confed/compare/v0.14.1...v0.15.0
[0.14.1]: https://github.com/hxmn/confed/compare/v0.14.0...v0.14.1
[0.14.0]: https://github.com/hxmn/confed/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/hxmn/confed/compare/v0.12.0...v0.13.0
[0.12.0]: https://github.com/hxmn/confed/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/hxmn/confed/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/hxmn/confed/compare/v0.9.2...v0.10.0
[0.9.2]: https://github.com/hxmn/confed/compare/v0.9.1...v0.9.2
[0.9.1]: https://github.com/hxmn/confed/compare/v0.9.0...v0.9.1
[0.9.0]: https://github.com/hxmn/confed/compare/v0.8.2...v0.9.0
[0.8.2]: https://github.com/hxmn/confed/compare/v0.8.1...v0.8.2
[0.8.1]: https://github.com/hxmn/confed/compare/v0.8.0...v0.8.1
[0.8.0]: https://github.com/hxmn/confed/compare/v0.7.5...v0.8.0
[0.7.5]: https://github.com/hxmn/confed/compare/v0.7.4...v0.7.5
[0.7.4]: https://github.com/hxmn/confed/compare/v0.7.3...v0.7.4
[0.7.3]: https://github.com/hxmn/confed/compare/v0.7.2...v0.7.3
[0.7.2]: https://github.com/hxmn/confed/compare/v0.7.1...v0.7.2
[0.7.1]: https://github.com/hxmn/confed/compare/v0.7.0...v0.7.1
[0.7.0]: https://github.com/hxmn/confed/compare/v0.6.5...v0.7.0
[0.6.5]: https://github.com/hxmn/confed/compare/v0.6.4...v0.6.5
[0.6.4]: https://github.com/hxmn/confed/compare/v0.6.3...v0.6.4
[0.6.3]: https://github.com/hxmn/confed/compare/v0.6.2...v0.6.3
[0.6.2]: https://github.com/hxmn/confed/compare/v0.6.1...v0.6.2
[0.6.1]: https://github.com/hxmn/confed/compare/v0.6.0...v0.6.1
[0.6.0]: https://github.com/hxmn/confed/compare/v0.5.1...v0.6.0
[0.5.1]: https://github.com/hxmn/confed/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/hxmn/confed/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/hxmn/confed/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/hxmn/confed/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/hxmn/confed/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/hxmn/confed/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/hxmn/confed/releases/tag/v0.1.0
