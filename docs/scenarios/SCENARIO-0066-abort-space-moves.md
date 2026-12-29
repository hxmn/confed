# SCENARIO-0066: Aborting a space move

The user aborts a move.

- Before the server has moved anything, abort puts titles back, also when the answer to the rename was lost and the journal does not know of it.
- Once the server has moved the pages, or has accepted the request and is still working on it, abort is refused with the command to use instead. Abort asks the server, because the journal may have missed the move. Resume then finishes it.
