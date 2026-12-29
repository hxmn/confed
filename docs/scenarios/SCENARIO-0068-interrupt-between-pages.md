# SCENARIO-0068: Ctrl-C between pages

The user presses Ctrl-C while a push or a pull is working through several pages.

- The engine finishes the page in hand and starts no other. The outcome says what was done and is marked `interrupted`, in the JSON too; the field is there only when it is true.
- Nothing is half-written: an interrupted push has sent nothing for the pages it did not reach, and their edits are still local changes. The next push sends them.
