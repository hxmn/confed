# SCENARIO-0059: Attachment checks that fail or wait

The server cannot answer about attachments, or the user puts them off.

- A search that fails is reported, and the next check covers the gap. Attachments that cannot be listed are not gone: the ones here stay, and the listing is still owed.
- `--no-attachments` leaves the sidecar's files alone, and the next pull does what was put off. A dry run reports the change and downloads and removes nothing. Fetching one named page leaves the space-wide check alone.
- A comment that shows a file the page does not have is pointed out by the pull that brings the comment. A quiet pull does not repeat it, and naming the page asks again.
- State rebuilt from the cache gets the cached lists, then asks only for what changed since. The cache learns a page's attachments also when its comments could not be read.
