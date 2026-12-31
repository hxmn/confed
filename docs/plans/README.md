# confed — Plans

Design docs: [`docs/design/`](../design/01-architecture.md). `CHANGELOG.md` says what each
release added.

The first eleven plans ran from the first workspace in August 2026 to the fixes from the
first live Cloud run in 0.25.0. All are finished or superseded and name things that have
changed since, so they are in `obsolete/`: each opens with a note on what shipped, what was
dropped and what changed name. What is still to do is in the [backlog](../backlog/).

## Dropped

Planned once and decided against, so not to be picked up by mistake: a hidden `confed
convert` command (doctor's self-test runs in-process), `trycmd` help goldens, a nightly
fuzz workflow (removed in 30636c2; `make fuzz` by hand), cargo-dist (replaced by
`release.yml`), a separate `MockConfluence` crate (replaced by `MockClient`), a recorded
TUI demo, a release "sanity checklist".

## Plans

| Phase | Outcome |
|---|---|
| [01 Foundation](obsolete/PLAN-0001-foundation.md) | done |
| [02 API clients](obsolete/PLAN-0002-api-clients.md) | done |
| [03 Conversion](obsolete/PLAN-0003-conversion.md) | done; `confed convert` dropped |
| [04 Sync engine](obsolete/PLAN-0004-sync-engine.md) | done |
| [05 Commands](obsolete/PLAN-0005-commands.md) | done; PDF export not built |
| [06 TUI](obsolete/PLAN-0006-tui.md) | done |
| [07 Comments](obsolete/PLAN-0007-comments.md) | done; carried further by phase 10 |
| [08 Agent docs](obsolete/PLAN-0008-agent-docs.md) | done |
| [09 Testing & release](obsolete/PLAN-0009-testing-release.md) | partly done, partly superseded (`MockClient`, `release.yml`) |
| [10 Inline marks](obsolete/PLAN-0010-inline-marks.md) | done; highlighting not built |
| [11 Cloud fixes](obsolete/PLAN-0011-cloud-fixes.md) | done in 0.25.0; L3 reverted |

## Working on the backlog

- One change per commit, with its test in the same commit (`docs/CONVENTIONS.md`).
- Test first, offline; reproduce the shape of a real-instance problem, never its content.
- When an item ships, move its file to `backlog/done/`; when it is decided against, to
  `backlog/rejected/`. When a decision changes, record it in an [ADR](../adrs/).
