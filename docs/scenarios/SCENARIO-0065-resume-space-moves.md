# SCENARIO-0065: Resuming an interrupted space move

confed stops in the middle of a move, and the user resumes it from the journal.

- The resume continues where the move stopped, and asks the server first whether the pages have moved already. The server is never asked to move twice.
- A fetch or a pull of the source space in between, which sees the pages gone from it, does not strand them.
- A link fix that failed is tried again, also on a page with another link that reaches nothing. That dead link is reported once.
