# SCENARIO-0013: A large space

Tests: `crates/confed-core/tests/e2e/scenario_0013_large_space.rs`, a slow test, run by `make e2e-all`.

1. A workspace with 5,000 pages is written to disk.
2. `status` scans it.

Expected: every page is found. The time is printed; the goal is under a second in a
release build.
