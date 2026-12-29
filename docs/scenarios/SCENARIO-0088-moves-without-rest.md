# SCENARIO-0088: Move pages on a server without the REST move

The Data Center has no REST route for a move, so confed uses the web UI's move action.

- The dry run says which way the pages will move. Several trees move one after the other, each in a
  background task that confed waits for.
- An action that wants a session's token gets one. When it refuses scripts altogether, or does not
  exist, the move is exit 9. The whole plan is shown all the same, and other problems come first.
- Reordering within a space goes the same way, and without `--push` it is refused: no file could carry
  it.
- Nothing probes the move unless `--probe-move` asks for it, and `--offline` sends nothing at all.
