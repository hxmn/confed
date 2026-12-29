# SCENARIO-0055: Reading a page's comments again

The user asks for one page, or for everything, so that comments are read whatever the search says.

- Naming a page, `--force` and `--reset` read the comments again. That is the only way to see a deletion, since a deleted comment is in no search result. Fetching one named page leaves the space-wide check alone.
- Comments that cannot be read are not comments that are gone: the ones here stay, the failure is reported, and the read is still owed. A read owed for a deleted page is dropped.
- Reading the comments does not settle a body that is still owed: the page would keep its old text under the new version.
- State rebuilt from the cache gets the cached comments, then asks only for what changed since. A cache that does not say how current it is, and a page that left the listing and came back, are read in full.
- A dry run reports the change and leaves the file.
