# SCENARIO-0061: Attachments of renamed pages

Pages are renamed on the server, and each sidecar is named after its page.

- A renamed page takes its sidecar along and nothing is downloaded again. The copy of an attachment deleted in the meantime is removed, not carried over to be pushed back.
- When two pages swap titles, or one takes the title another just left, neither sidecar can follow. The attachments are downloaded, and a file of the same name that belongs to the other page is replaced, not kept as local work to push over the wrong page.
- A pull that fails partway leaves every page it wrote with its attachments; without them the page would read as if they were deleted.
