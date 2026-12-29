# SCENARIO-0072: Pull a space and read its status

Someone pulls the space, works on the files, and asks where things stand.

- Children land in a directory named after their parent, and the tree is clean after a pull. `fetch`
  learns about pages without writing any file.
- A filter that matches no page pulls nothing and touches nothing, with a warning. A folder is a
  scope; a path that names no page is exit 6.
- When `.state.db` was rebuilt, as in a fresh clone of a repository that does not track it, `pull`
  takes every file back on the version it names. Unpushed edits survive.
- `status` names a file moved by hand, counts attachments waiting to be pushed, and with `--fetch`
  says when a page could not be read, so what it shows is partly old.
- Like in git, a page path is relative to the current directory, then to the workspace root; a miss
  suggests the closest page. A path outside the workspace, or an id that would climb through a URL,
  is refused before anything is sent.
