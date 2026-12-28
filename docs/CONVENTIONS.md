# Rust Engineering Conventions

This document lives at `docs/CONVENTIONS.md` and is referenced from `AGENTS.md`.

## Naming

Follow the Rust API Guidelines on naming. The rules below add to them.

1. **One thing, one name.** The same thing has the same name everywhere, and different things
   have different names. Terms are defined in `docs/TERMS.md`; add a new term there before using it.
2. **Names are short and clear.** Aim for one or two words. Three is fine. Four is the limit, and
   only when dropping a word would make the name ambiguous. When short and clear conflict, clear wins.
   1. The limit applies to modules, crates, statics, feature flags, constants, types, fields,
      variants, functions and parameters.
   2. These do not count toward it: the prefixes `is_`, `has_`, `as_`, `to_`, `into_`, `from_`,
      `with_`, `on_`, `try_` and `set_`, and the suffixes `_mut`, `_ref` and `_unchecked`.
   3. Abbreviations and single letters are fine for locals, closure parameters and generics.
      Established abbreviations are fine anywhere: `id`, `x`/`y`, `f` for a formatter, `cx` for a
      context. Everywhere else, spell the word out.
3. **Function names say what the caller gets.** Use the first form that fits:
   1. Constructs: `new`, `with_`, `from_`.
   2. Converts: `as_` is a free borrow, `to_` does work, `into_` consumes.
   3. Handles an event: `on_`.
   4. Answers a yes/no question: a predicate, as in `is_empty`, `has_children`, `contains`.
   5. Returns or derives a value cheaply: a noun without `get_`, as in `title()`, `page_url()`.
      A noun promises no I/O and no side effects. This rule is not strict: use a `get_` prefix
      where it fits.
   6. Anything else does work or has an effect: start with a verb, as in `write_page`, `parse_title`.
4. **Use words from the domain.** No `utils`, `helpers`, `common` or `misc`. Use `data`, `info`,
   `manager` and the like only when `docs/TERMS.md` defines them as domain terms.
5. **Test names are sentences.** They describe the behaviour, with no `test_` prefix and no
   length limit: `empty_title_is_rejected`.
6. **Some names are not ours to choose.**
   1. Ported code keeps the name used upstream, recased to Rust conventions. Such names are
      exempt from the rules above.
   2. Names read from outside the code are contracts: config keys, JSON keys, database columns,
      environment variables, subcommands, serialized enum variants and the flags `clap` derives
      from field names. When renaming, change the Rust side only and pin the external name with
      `#[serde(rename = "...")]`, `#[arg(long = "...")]` or the equivalent.

## Comments

7. **Avoid comments in code.** The code should explain itself. The exceptions:
   1. Doc comments (`///`, `//!`) on public items. They say what an item does and when to use it,
      never how it works.
   2. A `// SAFETY:` comment on every `unsafe` block, explaining why its preconditions hold.
   3. A one-line comment where a technical decision matters, saying why it matters here, with a
      link to the ADR. Collect trivial decisions, of a line or two each, in a single ADR and
      link to that.
   4. A one-line comment on a workaround for an external bug, with a link to the upstream issue or
      to `docs/specs`.

## Git

8. **Commits are atomic.** One logical change per commit, in Conventional Commits format, scoped
   to the module it touches: `fix(parser): reject empty title`.
9. **Commit messages are short.** Reference the relevant doc by ID, as in `PLAN-0012`.
10. **History is linear.** Rebase; do not merge.
11. **Push after each milestone and when the work is done.**

## Makefile

Each project must have a `Makefile` so that common tasks run the same way everywhere.
Required targets:

12. `make setup` installs everything needed for development.
13. `make build` builds everything.
14. `make format` formats everything.
15. `make lint` lints everything.
16. `make test` runs the fast unit tests. Budget: 1 minute, excluding build time.
17. `make test-all` runs all unit tests, with no time limit.
18. `make e2e` runs the fast end-to-end tests. Budget: 3 minutes, excluding build time.
19. `make e2e-all` runs all end-to-end tests, with no time limit.
20. `make check` runs the pre-commit checks: a subset of the checks above, defined by each project.
21. `make run` builds if needed, then runs the app. Skip for library-only projects.
22. `make install` installs the built binary on the local machine, with shell completions if it
    is a CLI. Skip for library-only projects.
23. `make docs` builds the docs and opens them in a browser if one is available.
24. `make docs-build` builds the docs without opening them.

Beyond the required targets:

25. If the repo contains more than one CLI or app, add a target per app:
    1. `make build-{name}` builds one app; `make build` builds all of them.
    2. `make install-{name}` installs one app; `make install` installs all of them.
    3. `make run-{name}` runs one app; `make run` runs the main one.
26. Use `.PHONY` for all targets.
27. Add any other targets that suit the project.
28. The Makefile is a facade: targets call other tools (`cargo`, `uv`) or scripts.
29. Scripts go in `scripts/`. They require Python 3.15 or later and use a `uv` shebang, PEP 723
    metadata for dependencies and `plumbum` for shell interaction.

## Where everything else goes

30. Term definitions go in `docs/TERMS.md`.
31. Technical decisions go in `docs/adrs/`, named `ADR-0000-decision-summary.md`.
32. Specifications of external contracts and APIs go in `docs/specs/`, named
    `SPEC-0000-spec-summary.md`.
33. Implementation plans go in `docs/plans/`, named `PLAN-0000-feature.md`.
34. End-to-end test scenarios go in `docs/scenarios/`, named `SCENARIO-0000-scenario-summary.md`.
35. Tasks discovered during implementation for the project go in `docs/backlog/`, named
    `BACKLOG-0000-summary.md`.
36. Tasks discovered during implementation for the dependencies go in
    `docs/backlog/{dependency_name}/`, named `BACKLOG-{DEPENDENCY_NAME}-0000-summary.md`.
37. `TODO` and `FIXME` items go in the backlog.
38. In the names above, replace `0000` with the highest number ever used in that directory plus
    one, zero-padded to four digits. Start at `0001`.
