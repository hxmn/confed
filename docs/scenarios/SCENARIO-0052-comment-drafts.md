# SCENARIO-0052: Comment drafts in the sidecar

The user reads comments in `comments.md` and writes drafts there.

- A draft is posted by push and becomes a normal entry. A draft that the server refuses is one failure (exit 8): the page edits and the other comments are still pushed and reported, and the draft is kept. A post whose answer was lost is not repeated.
- Mentions and page links are written in Markdown, as in the page body, and arrive as the real elements. Comments read back show them the same way, not as raw `confluence` blocks.
- Unsent work, a queued resolve included, survives a pull and goes with a renamed page. A resolve is dropped once the thread is resolved on the server.
