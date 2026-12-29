# SCENARIO-0030: Notice new comments and files on Cloud

A sync wants to know which pages got a comment or a file since the last one. That leaves the page's
version alone, and v2 lists comments and attachments one page at a time only.

- A CQL search over the space, through v1, answers with the pages.
- It needs the space's key, which is looked up when only the numeric id is at hand.
