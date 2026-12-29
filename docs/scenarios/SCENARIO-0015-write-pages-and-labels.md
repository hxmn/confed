# SCENARIO-0015: Write pages and labels on Data Center

A push updates, creates and deletes pages, and brings their labels in line.

- An update sends the version number it was given, unchanged. A stale one is a conflict.
- A new page is posted with its space, parent and body, then gets its labels.
- A label refused after the page exists does not undo the create: the page comes back with the
  labels it has, so that its id is recorded and the next push does not create it twice.
- Label names are encoded in the request that removes them.
- Pages and attachments are both deleted as content.
