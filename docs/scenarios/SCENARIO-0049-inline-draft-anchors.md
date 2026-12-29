# SCENARIO-0049: The text an inline draft is anchored to

The user comments on a chosen piece of text, and the page changes around it.

- A comment on the start of a paragraph, on a whole paragraph, or right after inline markup is posted on exactly the text asked for, and every report says so. In the file the mark may sit a character in, so that the paragraph stays a paragraph.
- With marks off, an anchor is found again after its text moves, and flagged when the text is gone. It is never attached to the wrong place.
- A mark pasted from another page is reported and left out of what is sent.
- When the post reached the server and its answer was lost, the next push finds the comment on the page, does not post it again, and gives the mark its id.
- The dry run lists a sidecar draft as the inline comment it is, with its anchor and occurrence, and a reply as a reply.
