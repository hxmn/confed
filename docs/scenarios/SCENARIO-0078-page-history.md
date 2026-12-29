# SCENARIO-0078: Read a page's history

Someone asks what happened in the space, and brings an old version back.

- `log` without a page lists recent activity across the space, newest first, with version and author.
  `log --local` answers from the state database, with no credential.
- An old version can be read, compared with the file, and restored as a local change, which a push
  sends as a new version.
- `open` prints a page's URL with no credential at all.
