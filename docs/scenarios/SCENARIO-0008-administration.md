# SCENARIO-0008: Administration

Tests: `crates/confed/tests/e2e/scenario_0008_administration.rs`, run by `make e2e`.

1. The real `confed` binary runs against a mocked server that knows users, groups and
   permissions.
2. Commands create, change and delete them, with `--dry-run` and without.

Expected: a dry run changes nothing, and what the server refuses ends in the documented exit
code.
