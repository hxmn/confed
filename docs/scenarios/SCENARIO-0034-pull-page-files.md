# SCENARIO-0034: Pull writes the page tree as files

The user pulls a space whose pages are nested, and pulls again after pages were renamed in the browser.

- Every page becomes one Markdown file; children live in a directory named after their parent. A second pull with no server change does nothing.
- A server rename moves the file, its sidecar and its children, unless the user renamed the file first: then the user's file name stays and only the title changes. The page can still be pulled by the path its file has now.
- Two pages never share a file. A page renamed onto a sibling's name, or a new page that sorts before it (names that differ only in case are one file on macOS), gets a name of its own; the sibling keeps its file and its unpushed edit. Pages that swap titles both end up on disk once, with the body that belongs to their id.
- The engine reports progress while it works, and a dry run says it is checking, not writing.
