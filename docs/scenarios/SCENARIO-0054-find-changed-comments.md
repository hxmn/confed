# SCENARIO-0054: Finding comments that changed

A comment is added or edited in the browser on a page that nobody touched. A comment has a version of its own, so the page listing cannot show the change; fetch searches for it.

- A plain pull brings the change to the sidecar and to the mark in the body, and reports the page as updated for its comments only. A pull with nothing new costs one search and reads no page's comments.
- The search reaches back to the last check, however long ago that was. Without an earlier check, every page's comments are read once. A mark from the future (the clock was ahead) is not trusted.
- A search that fails is reported and not taken for "nothing changed"; the next check covers the gap. When more changed than the search will list, every page is read.
