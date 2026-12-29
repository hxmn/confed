# SCENARIO-0094: Let an agent administer a site

An agent is asked for a new space, and a group with the members and the permissions of another
space's group.

- `doctor --fix` writes the administration section into the root's agent files, and the commands it
  gives work as written.
- The whole task takes three calls at the root, and each result is enough to confirm its change.
