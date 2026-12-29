# SCENARIO-0090: Ask an instance root

A program asks the root where a page is and how the spaces are.

- `instance locate` and `tree` name pages by id, URL and path. A page that is pulled nowhere is found
  only with `--remote`.
- `status --summary` counts, and `--select` prints just the part asked for. A selection that cannot be
  read is exit 2 before anything runs.
- Agent files written by an older confed are named by every instance command until
  `instance doctor --fix`.
- `--progress jsonl` writes one JSON event a line to stderr. A reader that closes the pipe causes no
  panic.
