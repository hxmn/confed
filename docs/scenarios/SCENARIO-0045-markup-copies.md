# SCENARIO-0045: A copy of the Confluence markup beside each page

The user wants to see what a page was converted from.

- Every page keeps a copy of its storage in its sidecar (`storage.xml`). Confluence sends a body as one line, so the copy is laid out to be read; nothing else in it changes.
- The copy follows the page through pull and push, goes with it when it is deleted, and is never uploaded as an attachment.
- A missing, stale or hand-edited copy is put right by the next pull, also for pages that did not change. A correct one is not rewritten, and a scoped pull touches only its own pages.
