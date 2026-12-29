# SCENARIO-0041: Moving pages within a space

A page is moved under another parent, in the browser or by editing `parent_id`.

- A page moved on the server moves its file, also when the file has local edits (Cloud moves a page without a new version). The edit is kept, and the push that sends it leaves the page where the server put it.
- Removing `parent_id` makes the page top-level. It is placed beside a page that really is at the top, not beside one in a folder, which would put it in the folder.
