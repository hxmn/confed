# SCENARIO-0027: Write pages and labels on Cloud

A push updates, creates, moves and deletes pages, and brings their labels in line.

- An update sends the version number it was given, unchanged. A stale one is a conflict, whether
  Cloud answers 409 or a 400 that complains about the version.
- A new page is posted through v2 and gets its labels through v1.
- A page with no parent is created at the top of the space, as its file at the top of the workspace
  says. Without being asked for that, Cloud puts it under the home page.
- Pages are deleted through v2 and moved through v1. Labels are read from v2 and removed through
  v1.
