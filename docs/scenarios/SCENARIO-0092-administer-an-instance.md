# SCENARIO-0092: Administer a site from its root

An administrator runs `confed admin` at the root, with no `-C` and no script around it.

- The shared credential is used, or a workspace's own when there is none. The space is a flag or a
  target, in either order with the subject; when none is named, that is said before the server is
  asked.
- `perms list` narrows to one subject, and `--compact` gives one entry a subject. `spaces`
  given names does not list the site.
- A change reports what it came to: everything the subject holds, or who was added, who was in
  already, who is unknown and who is in the group now. An unknown user stops nobody else.
- A group can be created with the members of another. A second run has nothing to do and says so.
