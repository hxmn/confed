# SCENARIO-0002: Sync on both flavors

Tests: `crates/confed-core/tests/sync_scenarios.rs` and `cross_space.rs`, run by `make e2e`.

1. A workspace is bound to a space on `MockClient`, once as Cloud and once as Data Center.
2. Pages, comments and attachments change locally, on the server, or on both sides.
3. The workspace fetches, pulls, resolves and pushes; pages move between spaces.

Expected: no local or server content is lost, untouched blocks go up byte for byte, and a
second run has nothing to do.
