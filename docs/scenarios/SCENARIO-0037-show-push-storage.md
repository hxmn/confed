# SCENARIO-0037: A dry run shows what an edit sends and loses

The user runs `push --dry-run`, with and without `--show-storage`.

- With `--show-storage`, the dry run shows the storage each page body and comment would be sent as, built the way the push builds it, and sends nothing.
- An edit to a block with formatting that Markdown cannot carry is named, with what it loses, before anything is sent. An edit to a plain paragraph loses nothing and says nothing.
