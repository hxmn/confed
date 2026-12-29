# SCENARIO-0085: Keep a site's spaces under one root

Someone gathers the workspaces of one site under an instance root and works on all of them at once.

- `instance adopt` registers existing workspaces and moves their one credential to the root; every
  workspace still works by itself. When they hold different accounts no credential moves, and
  workspaces of two sites are refused by name.
- `instance clone` takes the missing spaces, so a second run does nothing. A root without a shared
  credential gives each new space its own.
- A personal space goes to a folder with `@`, never `~`, which a shell reads as a home directory.
- Registering a space elsewhere needs `--force`. Removing one with its files is refused while it has
  attachments that were never pushed.
- `instance status` reports every space, and one that fails is exit 8. `instance push` reports a
  space whose plan was refused beside the others.
