# SCENARIO-0093: Copy permissions between spaces

An administrator gives a space the permissions of another.

- One subject's permissions, or all of them, are copied and read back. A dry run says what it would
  grant, a second run sends nothing, and what cannot be copied says why, each with its kind.
- A deleted group and an unknown user can still hold permissions in the source. The first fails, the
  second is skipped, and everybody else is copied.
- A new space can take the permissions in the command that creates it. What the copy needs is checked
  before the space exists; when it fails afterwards, the result says so and `perms copy` finishes it
  without granting anything twice.
