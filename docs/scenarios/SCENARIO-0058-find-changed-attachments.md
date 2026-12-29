# SCENARIO-0058: Finding attachments that changed

A file is attached, replaced or deleted in the browser. An attachment has a version of its own, so the page's version does not change; fetch searches for it.

- A plain pull brings the file down, also one dropped into a comment, which Confluence stores on the page. A pull with nothing new costs one search and lists no page's attachments. Only the file that changed is downloaded.
- A deleted attachment is in no search result. Naming the page, `--force` or `--reset` sees it: the entry leaves the frontmatter and the copy leaves the sidecar.
- A workspace that never made this check (last synced by confed 0.9.0 or older) lists every page's attachments once.
