# BACKLOG-0001: Rm keep local

Area: Sync and content.

**`rm --keep-local` does nothing.** It returns before anything is recorded, and a push
sees a deletion only when the file is gone, so the page is neither kept as deleted nor
deleted (`confed-core/src/local.rs` `remove_pages`). `docs/commands.md` promises
"record the deletion but keep the file".
