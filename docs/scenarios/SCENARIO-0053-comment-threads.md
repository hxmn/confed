# SCENARIO-0053: Editing, deleting and answering comments

The user edits, deletes and answers posted comments.

- An edited or deleted comment changes on the server, in the sidecar and in the marks; replies go with their thread. Data Center leaves the marker of a deleted comment in the page: it is listed as an orphan, and pruning takes it out as one new version with the text kept.
- Inline threads are one level deep on Data Center, as in its web UI, so a reply to a reply goes to the root of the thread. Page-comment threads nest.
- The `comment ... --push` shortcuts send that page's comment work and nothing else.
- Comment work on a page that is gone from the server fails for that page only and keeps the drafts, also for a file confed no longer tracks. Pull keeps such a page until `--force`, which lists the draft as discarded and removes the emptied folder.
