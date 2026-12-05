# confed — Plan

Design docs: [`docs/design/`](../design/01-architecture.md). `CHANGELOG.md` says what each
release added.

The implementation plan ran in eleven phases, from the first workspace in August 2026 to
the fixes from the first live Cloud run in 0.25.0. All of them are finished or superseded,
and their files are kept in [`archive/`](archive/) as history: each opens with a note on
what shipped, what was dropped and what changed name since. What is still to do is the
backlog below — checked against the code on 2026-12-05.

## Open work

Grouped by area; within a group, roughly by how much a user would notice. Ids such as
L3 or CM-12 are the findings of [phase 11](archive/11-cloud-fixes.md), which describes each.

### Sync and content

- **`rm --keep-local` does nothing.** It returns before anything is recorded, and a push
  sees a deletion only when the file is gone, so the page is neither kept as deleted nor
  deleted (`confed-core/src/local.rs` `remove_pages`). `docs/commands.md` promises
  "record the deletion but keep the file".
- **L3:** `push -m` is not recorded on the first version of a page it creates, on either
  flavor. A fix was reverted (77f70c0): Cloud's v2 create accepts the message and drops it.
- **SYNC-7:** a file moved by hand into another page's folder is not read as a parent
  change, and its sidecar does not follow (status names the move, nothing more).
- **CONV-11:** literal tabs, and the space after a `<br />`, do not round-trip (titles do).
- **L2/INST-10:** a `status` lint for relative `.md` links that point at nothing.
- **CM-12:** a queued resolve the server refuses is sent again on every push, and `status`
  does not show it.
- **L6:** `.state.db` and `.pages.db` are created 0600, but an existing 0644 file is not
  tightened, and `doctor` does not warn about it.
- **CM-18** (accepted for now): files attached to comments are not downloaded; a warning
  says so.

### Comments

- `mkdocs` / `export --comments highlight`, and TUI highlighting of marked spans with
  jumps between them ([design 06](../design/06-inline-comment-marks.md) §7).
- `comment add --editor`.
- A warning when someone edits an existing comment's body in the sidecar (the next
  refresh overwrites it).
- A `doctor` check for orphaned *comments* (it checks orphan markers today).

### Instance roots

- `instance cp` ([design 07](../design/07-instance-roots.md) §8): designed, not built.
- INST-5 leftovers: an interrupted `instance mv --json` prints no envelope; `instance
  resume -q` is not quiet; role grants have no `held` read-back; `instance doctor`
  contradicts its own journal check during an unfinished move; `doctor` and `config
  --list` misreport a workspace that uses the root's credential; `doctor --fix` of a rules
  copy reports the detail from before the fix.

### Testing

- A live re-run of the phase 11 repros the live Cloud suite does not cover, first the P0s:
  CM-4 (a marker someone adds, then a push of another edit), CM-9, CM-11, TREE-2, CONV-3,
  and edited blocks for CONV-2 and CONV-5.
- A repeatable Data Center live suite (Docker, or a written runbook) to match the Cloud
  one; DC was last checked live by hand on 9.5.
- Property tests: the slugger (R6); re-anchoring on a perturbed corpus, asserting it
  orphans rather than mis-anchors (R4); "no un-pushed local content is lost" in the sync
  state-machine test.
- Coverage (llvm-cov) and benchmarks (1k-page fetch plan, 1 MB convert; status on 5k
  pages has an ignored scale test).
- A test for `push --interactive` through an input abstraction; failure tests for each
  `doctor` check.
- Run the agent cheat-sheet examples from the template itself; check `docs/commands.md`
  against `confed commands --json` so the flag lists cannot drift.
- A docs-only fresh-eyes run of the quickstart against a sandbox site.

### Release and distribution

- Turn on crates.io publishing (`AGENTS.md` "crates.io"; repository variable
  `PUBLISH_CRATES`) and switch the README's install line to `cargo install confed`.
- TLS: rustls deprecates its ring provider (0.23.48) for lacking post-quantum key exchange.
  Moving to aws-lc-rs changes the C build of the musl and Windows targets and adds the
  OpenSSL licence to what `deny.toml` must allow; try it with a manual run of the release
  workflow (`confed-api/src/http.rs` `tls_config`).
- Optional: Homebrew formula, install scripts, a universal macOS binary.

## Dropped

Planned once and decided against, so not to be picked up by mistake: a hidden `confed
convert` command (doctor's self-test runs in-process), `trycmd` help goldens, a nightly
fuzz workflow (removed in 30636c2; `make fuzz` by hand), cargo-dist (replaced by
`release.yml`), a separate `MockConfluence` crate (replaced by `MockClient`), a recorded
TUI demo, a release "sanity checklist".

## Phases (archived)

| Phase | Outcome |
|---|---|
| [01 Foundation](archive/01-foundation.md) | done |
| [02 API clients](archive/02-api-clients.md) | done |
| [03 Conversion](archive/03-conversion.md) | done; `confed convert` dropped |
| [04 Sync engine](archive/04-sync-engine.md) | done |
| [05 Commands](archive/05-commands.md) | done; PDF export not built |
| [06 TUI](archive/06-tui.md) | done |
| [07 Comments](archive/07-comments.md) | done; carried further by phase 10 |
| [08 Agent docs](archive/08-agent-docs.md) | done |
| [09 Testing & release](archive/09-testing-release.md) | partly done, partly superseded (`MockClient`, `release.yml`) |
| [10 Inline marks](archive/10-inline-marks.md) | done; highlighting not built |
| [11 Cloud fixes](archive/11-cloud-fixes.md) | done in 0.25.0; L3 reverted |

## Working on the backlog

- One finding or change per commit, with its test in the same commit (`AGENTS.md`).
- Test first, offline; reproduce the shape of a real-instance problem, never its content.
- When an item ships, delete it here — the changelog keeps the record. When a decision
  changes, record it in [design 05](../design/05-open-questions.md).
