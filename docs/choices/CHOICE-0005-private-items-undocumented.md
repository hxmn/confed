# CHOICE-0005: No doc comments on private items

**Status:** pending

**Question:** Rule 7 allows doc comments on public items. Private functions, modules and tests had about 2,300 lines
of them.

**Options:** read the rule as covering any `///`; or as written.

**Chosen:** as written. What a future change would break without is an entry in
[ADR-0021](../adrs/ADR-0021-small-decisions.md) or a spec, linked from the line it explains; what a test
covers is in its scenario. `///` on `clap` items stays, since it is the `--help` text.

**If changed:** bring the comments back from acb781c, the commit before the first round of this.
