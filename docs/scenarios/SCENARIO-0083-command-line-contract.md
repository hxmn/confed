# SCENARIO-0083: Drive confed from a program

A script or an agent runs confed and reads what it prints.

- Every command publishes a schema for its `result`, and every `--json` run in these tests is checked
  against it. `confed commands` prints the command tree with no workspace and no network.
- A command line that cannot be read is answered in the JSON envelope when JSON was asked for, with
  exit 2. A bare invocation is a usage error.
- Settings that cannot work are refused with exit 2, and an unset one reads the same through `--get`
  and `--list`. Boolean environment variables take `1` and `0`.
- Redirected output has no carriage returns and no escape codes. `--silent` is accepted beside the
  flags it overlaps. The TUI refuses to run without a terminal.
