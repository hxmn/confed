# 05 — Decisions & Risks

These started as open questions, each with a recommended default the plan assumed. All
twelve are now settled by what shipped; each records its outcome as of 0.25.0
(checked against the code on 2026-12-05). Numbered for reference (Q1…); risks follow.

## Decisions

**Q1 — Is `.state.db` git-ignored?**
Recommended: **yes** (see design 02 §4: derived cache, merge-hostile, rebuildable via
`init` + `fetch`). Alternative: a committed lightweight manifest (`.confed/manifest.yml`
with page ids/versions, no bodies) so a fresh git clone knows the base versions without
network. Could be added later without breaking anything.
*Decided as recommended:* `init` git-ignores `.state.db`, `.pages.db`, `.session.db` and
`.confed.lock`; no manifest was built.

**Q2 — Hierarchy representation: `Parent.md` + sibling `Parent/` dir (recommended) vs
`Parent/index.md`.** The sibling model matches your attachment-dir example and keeps
leaf pages as plain files; the cost is that renaming a parent touches two paths (confed
`mv` handles both atomically).
*Decided as recommended:* `Parent.md` beside `Parent/`.

**Q3 — Sync format on Cloud: storage vs ADF.**
Recommended: **storage everywhere** — one converter, one merge-base format, DC parity.
Risk: Atlassian is ADF-first on Cloud; some new elements may round-trip poorly through
their storage representation. Mitigation: `confed-converter` is format-agnostic at the
block-map layer, so an ADF backend can be added in a later major phase.
*Checked on a live Cloud site, 2026-12-01:* storage works for content confed writes — the
fixture corpus round-trips under Cloud's normalisation (it adds `ac:macro-id`,
`ac:local-id`, `data-layout`, re-serializes `<br/>` as `<br />`), and a push with no change
saves no version. It drops the id of a page link written by id (`ri:content-id`), so
links go by title. Editor-authored content needed work: emoji (`ac:name="blue-star"` with
`ac:emoji-fallback`), numbered table rows, inline smart links, task ids, editor panels
(`containerLevel`), invisible characters as named entities, and page layouts (Cloud wraps
the whole body of a page with any layout section in `ac:layout`). With those fixed, a page
made in the editor's own format with every kind of element comes back, after an edit of
one paragraph, with every other element as the editor stored it (the live test
`editor_elements_survive_an_unrelated_edit`). Decision: keep storage format on Cloud; no
ADF backend for now.

**Q4 — Admonition mapping: GitHub alerts (`> [!NOTE]`) — recommended — vs preserved
`confluence` fences.** Alerts are readable/editable everywhere but GitHub-specific;
fences are lossless but ugly for the most common macro. Configurable later if needed.
*Decided as recommended:* GitHub alerts, not configurable. A note panel reads as
`[!IMPORTANT]` so an edit keeps it a note panel.

**Q5 — Comment primary mechanism: sidecar file (recommended) with CLI as accessor, vs
CLI-primary with sidecar as read-only view.** Sidecar-primary keeps everything
offline-first and agent-editable with plain file tools; the CLI guarantees well-formed
edits. Justification in design 02 §5.
*Decided as recommended, then amended:* the sidecar holds threads, replies and resolves;
since [design 06](06-inline-comment-marks.md) new inline comments are written as marks
in the page body by default (`comment add --sidecar` opts out), and `comment edit`/`rm`
act on the server at once.

**Q6 — Deletions on push: skipped unless `--allow-delete` (recommended) vs symmetric
with other changes.** Accidental `rm -rf` of a directory should not silently delete a
Confluence subtree. Cost: one extra flag when you really mean it.
*Decided as recommended:* `push --allow-delete`.

**Q7 — Editing existing comment bodies**: out of scope for v1 (only add/reply/resolve).
Confluence permits editing your *own* comments; supporting it means tracking comment
body dirtiness. Recommended: defer.
*Decided differently (0.6.0):* `confed comment edit <id> -m` and `comment rm` change a
comment on the server at once. Editing a body in the sidecar is still not tracked; the
next refresh overwrites it.

**Q8 — Multi-space in one directory**: not supported in v1 (one dir = one space).
Recommended: keep; `clone` makes per-space dirs cheap.
*Decided as recommended:* one directory per space. Instance roots
([design 07](07-instance-roots.md)) group per-space workspaces under one root.

**Q9 — Concurrent-writer protection**: advisory `.confed.lock` per directory
(recommended) — protects against two confed processes, not against editors writing
mid-push (mitigated by hashing at plan time and atomic temp-file writes).
*Decided as recommended:* an OS lock on `.confed.lock`.

**Q10 — Minimum supported DC version**: recommended 8.x+ (PAT support landed in 7.9;
8.x simplifies testing matrix).
*Decided differently:* no minimum version. Features are gated where they need one: the
admin commands need 8.4/9.1, the inline-comment API is verified on 9.x and warns on other
majors, and basic auth covers servers without PATs. Verified against Data Center 9.5.

**Q11 — Inline comments in the page body**: shown as a stripped mark layer, with
`new` marks pushing as inline comments — see [design 06](06-inline-comment-marks.md),
which recorded its own open points; all are answered there (§11): Cloud keeps
re-inserted markers on a storage PUT (checked live, 2026-12-01), and `full` is the
default mark mode. *Decided.*

**Q12 — Cloud credentials: classic API tokens only.** *Decided 2026-12-01* (#112).
Atlassian now also issues scoped API tokens, which work only through its gateway,
`https://api.atlassian.com/ex/confluence/<cloud id>/wiki`, and OAuth 2.0 (3LO), which needs
an app registered with Atlassian, a browser round trip and refresh tokens. confed supports
neither: a classic token covers every use, and the docs say how to make one and what a
scoped token does instead (exit 3). Scoped tokens are the likelier to be wanted — an
organisation may forbid classic ones — and would need the cloud id looked up
(`<site>/_edge/tenant_info`), the gateway as the base for every request, web links still
built from the site's address, and the scopes confed needs listed; that is its own feature,
taken up when someone asks for it. OAuth stays out of scope for a command-line tool.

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
