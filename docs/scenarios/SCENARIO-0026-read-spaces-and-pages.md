# SCENARIO-0026: Read spaces and pages from Cloud

A pull lists the space and its pages, then reads the pages that changed.

- A space's numeric id is remembered: listing its pages by key does not ask for the space again.
- Listings follow the cursor in `_links.next`, which already holds `/wiki`: every item exactly
  once, in order. An answer without `next` ends the walk.
- A page's body, version, parent, labels and dates are read, and its space id is turned back into
  the key.
- What a folder sits under is read from the folder itself; a top-level folder has no parent.
- History comes from v2 and old bodies from v1. An empty version message counts as none.
- A CQL search goes through v1 as written; hits lose their highlight marks and gain a browser URL.
