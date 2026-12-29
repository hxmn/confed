# confed — Plans

Design: [ADR-0014](../adrs/ADR-0014-architecture.md). `CHANGELOG.md` says what each
release added.

The first eleven plans ran from the first workspace in August 2026 to the fixes from the
first live Cloud run in 0.25.0. All are finished or superseded and kept as history: each
opens with a note on what shipped, what was dropped and what changed name since. What is
still to do is in the [backlog](../backlog/).

## Dropped

Planned once and decided against, so not to be picked up by mistake: a hidden `confed
convert` command (doctor's self-test runs in-process), `trycmd` help goldens, a nightly
fuzz workflow (removed in 30636c2; `make fuzz` by hand), cargo-dist (replaced by
`release.yml`), a separate `MockConfluence` crate (replaced by `MockClient`), a recorded
TUI demo, a release "sanity checklist".

## Plans

| Phase | Outcome |
|---|---|
| [01 Foundation](PLAN-0001-foundation.md) | done |
| [02 API clients](PLAN-0002-api-clients.md) | done |
| [03 Conversion](PLAN-0003-conversion.md) | done; `confed convert` dropped |
| [04 Sync engine](PLAN-0004-sync-engine.md) | done |
| [05 Commands](PLAN-0005-commands.md) | done; PDF export not built |
| [06 TUI](PLAN-0006-tui.md) | done |
| [07 Comments](PLAN-0007-comments.md) | done; carried further by phase 10 |
| [08 Agent docs](PLAN-0008-agent-docs.md) | done |
| [09 Testing & release](PLAN-0009-testing-release.md) | partly done, partly superseded (`MockClient`, `release.yml`) |
| [10 Inline marks](PLAN-0010-inline-marks.md) | done; highlighting not built |
| [11 Cloud fixes](PLAN-0011-cloud-fixes.md) | done in 0.25.0; L3 reverted |
| [Command reference draft](PLAN-0012-command-reference.md) | superseded by [commands.md](../commands.md) |

## Working on the backlog

- One change per commit, with its test in the same commit (`docs/CONVENTIONS.md`).
- Test first, offline; reproduce the shape of a real-instance problem, never its content.
- When an item ships, delete its file: the changelog keeps the record. Its number is not
  used again. When a decision changes, record it in an [ADR](../adrs/).
