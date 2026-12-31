# SCENARIO-0010: Moves between spaces

Tests: `crates/confed-core/tests/e2e/scenario_0010_moves_between_spaces.rs`, run by `make e2e`.

1. Two workspaces of one instance are pulled from `MockClient`.
2. A page tree moves from one to the other, with links to it and from it.

Expected: the pages are tracked once, in the destination, both workspaces are clean, and every
link that reached a page still does.
