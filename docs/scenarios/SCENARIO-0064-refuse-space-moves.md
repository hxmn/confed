# SCENARIO-0064: Refusing a move to another space

The user asks for a move that cannot go through.

- The plan names every obstacle at once and writes nothing: local changes, a title taken in the destination, the space's home page (also below the moved root), a missing permission. New titles are checked in the source space and against each other. Page restrictions are a warning.
- When the server refuses (403, 409), everything stays as it was and the move can be aborted.
- A server without the move endpoint: the plan is made, so that a dry run can show it, and says why it cannot run. Running it is exit 9, never a copy and a delete.
