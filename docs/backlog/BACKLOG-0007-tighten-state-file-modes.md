# BACKLOG-0007: Tighten state file modes

Area: Sync and content.

**L6:** `.state.db` and `.pages.db` are created 0600, but an existing 0644 file is not
tightened, and `doctor` does not warn about it.
