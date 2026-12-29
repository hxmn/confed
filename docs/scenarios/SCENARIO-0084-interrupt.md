# SCENARIO-0084: Interrupt a command

Someone presses Ctrl-C while confed waits for the server. (Unix only: the test sends SIGINT.)

- A command that has no page to finish ends at once, with exit 130.
- A pull finishes the page in hand and reports what it did, marked as interrupted, with exit 130. The
  next pull does the rest.
