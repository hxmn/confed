# SCENARIO-0017: Comment on selected text on Data Center

Someone comments on a phrase of a page, replies in the thread and resolves it. Data Center has no
public API for this, so confed uses the one the page view calls. The tests replay the requests
captured from a 9.5.4 server in `crates/confed-dc/tests/fixtures/dc-inline`.

- A new comment sends what the browser sends in every field the server checks, and the comment
  comes back with its marker.
- A reply goes to the thread's own replies. A resolve sends the whole comment back.
- A comment with a mention or a page link is created with plain text in their place, since the
  server fails on them, and gets its real body right after: one comment, links intact.
- A footer comment cannot be resolved on Data Center, and confed says so.
- A server without this API is "unsupported"; the message names the step and the release. A refused
  selection is "rejected", with the status.
