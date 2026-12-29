# SCENARIO-0080: Keep the agent guide current

Someone has a hand-written `CLAUDE.md`, upgrades confed, and an agent asks what this confed can do.

- `init` and `doctor --fix` add the generated contract to the file and keep the text that was there. A
  second fix replaces the block.
- After an upgrade the contract describes the old confed. Every command says so in its warnings, and
  `doctor` reports it, until `doctor --fix` rewrites it.
- `version` answers without a workspace, a network or a checkout, release notes included. A `--since`
  that is no version is a usage error.
