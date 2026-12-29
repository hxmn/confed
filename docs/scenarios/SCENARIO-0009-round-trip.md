# SCENARIO-0009: down to Markdown and back

A page is rendered to Markdown and converted back, in whole or by pushing an edit.

- A `confluence` fence goes back up exactly as it stands, and equals its source but for the
  whitespace the printer laid out. An edited fence is accepted while it is well-formed; a
  corrupted one is refused with its line; deleting the fence deletes the macro.
- The whole body, regenerated, is well-formed and renders to the same Markdown again.
- An edited note panel stays a note panel, and an info panel beside it an info panel.
- A comment body, a fragment of storage, renders without any options.
