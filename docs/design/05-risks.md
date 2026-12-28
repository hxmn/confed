# 05 — Risks

The decisions this note used to hold are now [ADR-0001 to ADR-0012](../adrs/).

## Top risks & mitigations

| # | Risk | Mitigation |
|---|---|---|
| R1 | **Converter fidelity** — storage format has a long tail of macros/layouts; a bad round-trip corrupts real pages | Block-level patching (design 03 §3) bounds damage to edited blocks; preserved fences for everything unknown; corpus snapshot tests from day one; `push --dry-run` shows the exact storage diff; `sync_log` + server version history make every push revertible (`confed log` → restore) |
| R2 | **DC inline-comment API gaps** — the public REST API has no inline create/resolve | Since 0.5.0 confed uses the undocumented `rest/inlinecomments/1.0` plugin API for inline create, reply and resolve; it warns on majors other than 9 and maps 404/405 to exit 9. Resolving a *footer* comment on DC is still exit 9 |
| R3 | **Cloud rate limits** on large-space clone (thousands of pages + attachments) | Bounded pool + adaptive token bucket + `Retry-After`; resumable `fetch_queue`; `--since` incremental fetch |
| R4 | **Re-anchoring wrongness** for inline comments after heavy edits | Conservative matching thresholds; orphan rather than mis-anchor; never moved to another occurrence of its text; never delete server-side. A property test on a perturbed corpus is still to write |
| R5 | **Keyring absent** (headless/CI) | Automatic sqlite fallback at 0600 + doctor warning; document `CONFED_TOKEN` as the CI-preferred path (no persistence) |
| R6 | **Path/slug edge cases** (unicode titles, case-insensitive filesystems, long paths on Windows) | Slug rules in design 02 §1; collision suffixing (`~<id>`); case-insensitive collision and Windows device-name tests; CI matrix incl. Windows. A property test on the slugger is still to write |
| R7 | **Schema evolution** of `.state.db` / frontmatter / JSON output | Explicit schema versions in all three (`meta.schema_version` with stepwise migrations, frontmatter `confed.schema`, the envelope's `schema_version`); JSON schema files versioned in docs. No separate migrations table |
