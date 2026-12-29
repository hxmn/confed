# SCENARIO-0036: Pushing page edits

The user edits page files and pushes them.

- The edit reaches the server as a new version and the page is unchanged afterwards. Blocks the user did not touch go up byte for byte, even when the stored block map no longer fits the base.
- CRLF line endings and table padding are not changes. Neither is a blank line typed before the first text: confed drops it when it writes the file back, and the base must agree, or the page would read as modified after every push.
- The server may store an untouched macro with its parameters in another order. The file takes the server's text, and the next push does not send the macro again.
- A dry run uploads nothing. The outcome lists each page once, its files included, and one refused update does not stop the other pages.
