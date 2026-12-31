# SCENARIO-0012: An interrupted sync

Tests: `crates/confed-core/tests/e2e/scenario_0012_interrupted_sync.rs`, run by `make e2e`.

1. Two pages are edited, and a stop is requested.
2. The workspace pushes and pulls, then does so again without the request.

Expected: the first run stops between pages and says so; the second finishes the work.
