# SCENARIO-0011: Generated edits

Tests: `crates/confed-core/tests/e2e/scenario_0011_generated_edits.rs`, run by `make e2e`.

1. A sequence of local edits, server edits, pulls and pushes is generated.
2. It runs in a workspace against `MockClient`.

Expected: after every step no edit is lost and the server holds only whole pages.
