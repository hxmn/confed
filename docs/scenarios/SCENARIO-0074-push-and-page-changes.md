# SCENARIO-0074: Push edits and change pages

Someone pushes an edit, and creates, moves and deletes pages.

- `push --dry-run` lists the page and sends nothing. The real push sends the edit, and the tree is
  clean afterwards.
- The `--push` shortcuts report a request the server refused as `push` does: a non-zero exit and an
  entry in `errors`. `new --push` reports what `new` does, with the push beside it (schema 2).
- `mv <page> <dir>/` keeps the page's name, as mv(1) does. An existing folder without the slash means
  the same.
- `rm --dry-run` changes nothing. Unattended, only `--yes` confirms. `rm --push` deletes the pages
  named and leaves another page's edit unpushed.
- `mv`, `rm`, attaching a file and drafting a comment work with no credential and no server. `new`
  refuses while another confed holds the workspace lock.
