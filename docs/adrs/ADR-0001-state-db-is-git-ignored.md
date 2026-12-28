# ADR-0001: Is `.state.db` git-ignored?

Status: accepted. Was Q1 of design 05.

Recommended: **yes** (see design 02 §4: derived cache, merge-hostile, rebuildable via
`init` + `fetch`). Alternative: a committed lightweight manifest (`.confed/manifest.yml`
with page ids/versions, no bodies) so a fresh git clone knows the base versions without
network. Could be added later without breaking anything.
*Decided as recommended:* `init` git-ignores `.state.db`, `.pages.db`, `.session.db` and
`.confed.lock`; no manifest was built.
