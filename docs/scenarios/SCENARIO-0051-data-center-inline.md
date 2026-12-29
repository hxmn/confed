# SCENARIO-0051: Inline comments on Data Center

The user comments on text on a Data Center server, where confed uses the private inline-comment API of the web UI.

- Some releases save a new page version for each inline comment, and 9.5.4 does not. Either way the page is unchanged after the push, and a later edit elsewhere sends the commented block with its marker.
- When somebody else edited the page too, the new version is not adopted: it is a remote change for pull to merge.
- A draft on text that is in the file and not on the server is an unpushed edit. The edit goes up first and the comment after it, in one push. When the page cannot be pushed, the comment is refused (exit 7) instead of letting the server reject the selection.
- A sidecar draft can name an occurrence, replies to an inline thread go to the inline API, resolving works, and nothing is posted twice.
