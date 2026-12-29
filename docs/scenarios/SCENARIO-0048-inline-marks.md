# SCENARIO-0048: Inline comments shown as marks

The user reads a page with inline comments, and writes a comment by putting a `new` mark around text.

- An open inline thread is shown as a mark at its text and is never an edit. It leaves the body once the thread is resolved. `ids` mode drops the preview and `off` writes no marks. A mark that an editor stripped comes back on the next pull without touching the user's edits.
- A `new` mark becomes an inline comment on the right occurrence of repeated text. The base learns the marker the server added, so a later push does not wipe it out. Editing a commented paragraph keeps its thread attached.
- A comment inside a block kept as raw storage is listed in the sidecar and never marked in the body: the fence must stay byte-identical to the server's markup. The base, rendered again, equals the file also with marks in it.
- A conflicted file has no marks for existing threads and keeps the user's drafts. A malformed draft stops the push with its line, counted from the top of the file, before anything is uploaded.
- A pull without comments does not lose the place of a comment that spans formatting.
