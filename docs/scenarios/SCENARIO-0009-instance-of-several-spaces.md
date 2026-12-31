# SCENARIO-0009: An instance of several spaces

Tests: `crates/confed/tests/e2e/scenario_0009_instance_of_several_spaces.rs`, run by `make e2e`.

1. The real `confed` binary runs against a mocked server with several spaces.
2. An instance is made, spaces are added to it, and commands run in all of them.
3. A page tree moves from one space to another, and the move is interrupted, resumed and
   aborted.

Expected: one credential serves every space, a failure in one does not stop the others, and a
resumed move ends as an uninterrupted one.
