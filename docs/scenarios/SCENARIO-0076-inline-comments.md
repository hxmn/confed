# SCENARIO-0076: Comment on a piece of text

Someone comments on words in a page.

- The anchor must name one place. When it occurs more than once, confed refuses before anything is
  sent.
- On Data Center the server saves a new version of the page with the marker in it. confed adopts that
  version, so the tree is clean afterwards.
- Text that exists only inside a raw `confluence` table cannot carry a mark, nor can a comment of
  several lines. The draft goes to the sidecar, the result says so, and the dry run lists it.
- A marker in the page that no comment claims is listed, not hidden.
