# SCENARIO-0050: Comments whose text goes away

The user edits or deletes text that an open inline comment is attached to.

- Deleting commented text warns that the comment will be orphaned. Moving the paragraph to another page counts as deleting; an edit that keeps the text says nothing.
- With two occurrences of the same text, deleting the commented one orphans the comment. It never moves to the other occurrence: not by the push, the pull, a refresh or a later edit. This holds for a comment confed posted itself, and when the text left looks like the comment's surroundings.
- Somebody adds an inline comment in the browser, which on Cloud changes no version. A push of an edit elsewhere on the page keeps the new marker, and a pull brings the base up to date with it.
- Marks are only shown, not stored: with marks off, or after `pull --no-comments`, an edit to a commented paragraph still uploads it with its marker.
