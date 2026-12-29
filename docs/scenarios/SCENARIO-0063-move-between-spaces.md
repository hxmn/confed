# SCENARIO-0063: Moving pages to another space

The user moves a page tree from one space of an instance root to another, with both spaces checked out side by side.

- The server moves the root page and its children go with it. They keep their ids, comments and attachments, and leave the source workspace for the destination: files, sidecars, state rows and cached versions, with nothing downloaded again. Both workspaces are clean afterwards.
- An edit made after the plan arrives in the destination as a local change.
- A title the destination already has can get the source key added.
- Data Center's web move finishes in the background. confed waits for it and does not call it a failure.
- A `parent_id` in another space is refused by push, which names the command to use instead. A parent in the same space is an ordinary move.
