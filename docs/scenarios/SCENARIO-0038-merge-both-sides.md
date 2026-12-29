# SCENARIO-0038: Merging edits made on both sides

A page is edited here and in the browser.

- Edits that do not overlap merge. The local half is still a local edit: it is pushed, not recorded as the base, and a later remote change does not overwrite it. A changed parent survives the merge; a title changed on both sides is a warning.
- Overlapping edits leave conflict markers in the file. Until the user resolves them, push refuses the page, and every pull names it again (exit 4), whether or not the server moved on. The conflict survives a restart.
- Markers never go up, not even from a page recorded as clean.
- An edit based on an old version is refused until the page is pulled.
