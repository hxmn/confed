# SCENARIO-0047: Page bodies come from the cache

The user fetches a space again, with the state lost or the pages changed.

- A version already in `.pages.db` is never downloaded again. The cache survives the loss of the sync state, which is what a fresh clone looks like, and a revert to a cached version costs nothing.
- A new version is downloaded once and then cached. Losing the cache costs bandwidth, not correctness.
