# SCENARIO-0075: Attach, remove and receive files

Someone attaches a file to a page and removes it again, and someone else attaches one in the web UI.

- Attaching a file that is already in the page's sidecar keeps its bytes.
- `attach --rm` never reports a removal it did not make: with `--push` it deletes on the server,
  without it the deletion is staged, `push` reports it as skipped, and `push --allow-delete` applies
  it. A path is not a file name, so nothing outside the sidecar can be removed.
- A file attached in the browser reaches the workspace although the page keeps its version. A plain
  pull cannot see a deletion; naming the page does.
- When the search for changed attachments fails, there is a warning, not silence.
