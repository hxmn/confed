# SCENARIO-0040: Deleting pages, here and on the server

A page file is deleted here, or a page goes away on the server.

- A file deleted here is only reported. `--allow-delete` is needed to delete the page, so an accidental `rm -rf` does not take a Confluence subtree with it.
- A page gone from the server loses its file, and confed's own copies of its attachments. Files the user put beside it stay, with a warning. A page with local edits is kept and named with the reason, and the rest of the space is still pulled; `--force` lets it go.
- An archived page, and a page that leaves the part of the space the workspace is bound to (`--root`), count as gone. A folder under the root is on the way down, not the end of the subtree.
- A page that one listing skipped is not taken for deleted, and a fetch that would empty the whole space is refused. A page deleted before it was ever pulled is not reported.
