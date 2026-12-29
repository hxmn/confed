# SCENARIO-0018: Comment below a page on Data Center

Someone reads the comments of a page, and adds, edits or deletes one.

- One listing holds footer and inline comments, told apart by their inline properties. Replies
  keep their parent, resolved threads are marked, and inline ones carry the text and marker they
  hang on.
- A footer comment, or a reply to one, is created as content inside the page.
- Any comment, inline ones too, is edited with a version bump and deleted through the content API.
