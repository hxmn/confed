# Rust Engineering Conventions

This document lives at `docs/CONVENTIONS.md` and is referenced from `AGENTS.md`.

## Naming

Follow the Rust API Guidelines on naming. The rules below add to them.

1. **One thing, one name.** The same thing has the same name everywhere, and different things
   have different names. Terms are defined in `docs/TERMS.md`; add a new term there before using it.
2. **Names are short and clear.** Aim for one or two words. Three is fine. Four is the limit, and
   only when dropping a word would make the name ambiguous. When short and clear conflict, clear
   wins.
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
   6. Anything else does work or has an effect: start with a verb, as in `write_page`,
      `parse_title`.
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
20. `make pre-commit` runs the pre-commit checks: a subset of the checks above, defined by each
    project. Budget: 10 seconds.
21. `make pre-push` runs the pre-push checks: a subset of the checks above, defined by each
    project. Budget: 1 minute.
22. `make pre-release` runs the pre-release checks: every check, with no time limit.
23. `make run` builds if needed, then runs the app. Skip for library-only projects.
24. `make install` installs the built binary on the local machine, with shell completions if it
    is a CLI. Skip for library-only projects.
25. `make docs` builds the docs and opens them in a browser if one is available.
26. `make docs-build` builds the docs without opening them.

Beyond the required targets:

27. If the repo contains more than one CLI or app, add a target per app:
    1. `make build-{name}` builds one app; `make build` builds all of them.
    2. `make install-{name}` installs one app; `make install` installs all of them.
    3. `make run-{name}` runs one app; `make run` runs the main one.
28. Use `.PHONY` for all targets.
29. Add any other targets that suit the project.
30. The Makefile is a facade: targets call other tools (`cargo`, `uv`) or scripts.
31. Scripts go in `scripts/`. They require Python 3.15 or later and use a `uv` shebang, PEP 723
    metadata for dependencies and `plumbum` for shell interaction.

## Docs

32. Term definitions go in `docs/TERMS.md`.
33. Technical decisions go in `docs/adrs/`, named `ADR-0000-decision-summary.md`. Obsolete ones
    move to `docs/adrs/obsolete/`.
34. Specifications of external contracts and APIs go in `docs/specs/`, named
    `SPEC-0000-spec-summary.md`.
35. Implementation plans with checkable items go in `docs/plans/`, named `PLAN-0000-feature.md`.
    After an agent review, plans that contain misleading or obsolete information move to
    `docs/plans/obsolete/`. Never edit a finished plan.
36. End-to-end test scenarios go in `docs/scenarios/`, named `SCENARIO-0000-scenario-summary.md`.
    Scenarios that are no longer tested move to `docs/scenarios/obsolete/`.
37. Tasks discovered during implementation for the project go in `docs/backlog/`, named
    `BACKLOG-0000-summary.md`. Done items move to `docs/backlog/done/`, rejected ones to
    `docs/backlog/rejected/`.
38. Tasks discovered during implementation for the dependencies go in
    `docs/backlog/{dependency_name}/`, named `BACKLOG-{DEPENDENCY_NAME}-0000-summary.md`. Done
    items move to `docs/backlog/{dependency_name}/done/`, rejected ones to
    `docs/backlog/{dependency_name}/rejected/`.
39. `TODO` and `FIXME` items go in the backlog.
40. In the names above, replace `0000` with the highest number ever used in that directory,
    including its `obsolete/`, `done/` and `rejected/` subdirectories, plus one, zero-padded to
    four digits. Start at `0001`.
41. **Do not ask; choose and record.** When a question would otherwise go to the developer,
    whether a choice between options or a missing requirement, answer it yourself and keep
    working. This applies to planning and review sessions as well as implementation.
    1. Record each question in `docs/choices/`, named `CHOICE-0000-summary.md`, one file per
       question.
    2. The file has five parts, each a line or two: `Status`, the question, the options
       considered, the option chosen with the reason, and what would have to change if the
       developer picks differently.
    3. `Status` is `pending` when written. The developer sets it to `accepted`, or to `changed`
       with the new answer underneath.
    4. If the choice is a technical decision, also write the ADR that rule 33 requires, with
       `Status: provisional`, and link the two files to each other.
    5. At the start of a session, apply every `changed` choice, update its ADR, and set the
       choice to `accepted`.
    6. Accepted choices move to `docs/choices/done/`.
    7. List the new CHOICE IDs in the final message of the session.
    8. The one exception: stop and ask before an action that destroys data or cannot be undone.

## Errors

42. **Libraries return typed errors; binaries add context.** Library crates define error enums
    with `thiserror`, one per module or operation rather than one per crate. Binary crates use
    `anyhow` in `main` and command handlers, and attach `.context(...)` saying what was being
    attempted.
43. **Code outside tests does not panic on bad input.** No `unwrap`, `panic!`, `todo!` or
    `unimplemented!`, and no indexing with values derived from input: use `get`. Use `expect` only
    for an invariant that cannot fail, with a message that states the invariant:
    `expect("pattern is a literal")`.
44. **Error messages are lowercase with no trailing period.** They say what failed and do not
    repeat the message of the underlying error, which is reachable through `source()`. Binaries
    print the whole chain: format with `{:#}` or return the error from `main`.
45. **Public functions document their failures.** A fallible one has an `# Errors` section; one
    that can panic has a `# Panics` section. An `expect` allowed by rule 43 needs no `# Panics`
    section: use `#[expect(clippy::missing_panics_doc, reason = "...")]`.

## Lints

46. **Lint levels live in `Cargo.toml`.** Set them in `[workspace.lints]` and inherit with
    `[lints] workspace = true` in each member. Do not set individual lints with crate attributes
    or flags.
47. **The baseline** is below. `clippy.toml` sets `allow-unwrap-in-tests = true` and
    `allow-panic-in-tests = true`. These cover `#[test]` functions and `#[cfg(test)]` modules, not
    helpers in `tests/`, which return a `Result` instead.

    ```toml
    [workspace.lints.rust]
    missing_docs = "warn"
    unsafe_code = "warn"

    [workspace.lints.clippy]
    pedantic = { level = "warn", priority = -1 }
    unwrap_used = "warn"
    panic = "warn"
    dbg_macro = "warn"
    todo = "warn"
    unimplemented = "warn"
    undocumented_unsafe_blocks = "warn"
    allow_attributes = "warn"
    allow_attributes_without_reason = "warn"
    ```

48. **Warnings fail `make lint`, not the build.** Levels stay at `warn`; `make lint` runs
    `CARGO_BUILD_WARNINGS=deny cargo clippy --locked --workspace --all-targets --all-features`.
    Do not use `-- -D warnings`: it misses Cargo's own warnings, such as a member that does not
    inherit the workspace lints.
49. **Suppress with `#[expect]`, never `#[allow]`.** Put it on the smallest item that needs it,
    with a reason: `#[expect(clippy::too_many_lines, reason = "...")]`. When the lint fires only in
    some builds, make the attribute conditional:
    `#[cfg_attr(not(test), expect(dead_code, reason = "..."))]`.
50. **Unsafe code needs an ADR.** Mark the module with
    `#[expect(unsafe_code, reason = "ADR-0000")]`.
51. **Formatting is default `rustfmt`,** with no `rustfmt.toml`.

## Toolchain

52. **Pin the toolchain.** `rust-toolchain.toml` names an exact stable version and the
    `rustfmt` and `clippy` components. Nightly needs an ADR.
53. **Set `edition` and `rust-version` once,** in `[workspace.package]`. In unpublished projects
    `rust-version` matches the pinned toolchain. Published libraries declare the oldest version
    they support and test it in CI.
54. **Commit `Cargo.lock`.** Makefile targets pass `--locked`.
55. **A toolchain upgrade is its own commit:** `chore(toolchain): bump to 1.xx.0`. Fixes for new
    lints that also work on the old toolchain go in a commit before it; the rest go in the bump.

## Dependencies

56. **A new dependency is a technical decision.** Record it in an ADR; small ones go in the
    collected ADR from rule 7.3. Prefer the standard library, then a crate already in
    `Cargo.lock`. For a hard problem, prefer an established crate over your own implementation.
57. **Declare each version once,** in `[workspace.dependencies]`. Members use `workspace = true`.
    Skip for single-crate projects.
58. **Enable only the features in use.** Set `default-features = false` when the defaults pull
    in something unused.
59. **No wildcard versions.** No git or path dependencies from outside the workspace without
    an ADR. `deny.toml` sets `wildcards = "deny"` and `allow-wildcard-paths = true`; the latter
    applies only to crates with `publish = false`.
60. **`make lint` runs `cargo deny check bans licenses sources`,** configured in `deny.toml`, with
    `multiple-versions = "deny"`. Advisories change without a commit, so `make audit` runs
    `cargo deny check advisories` separately: daily in CI and before a release.

## Tests

61. **Unit tests live in the file they test,** in `#[cfg(test)] mod tests` at the bottom. When they
    outgrow the code, move them to a `tests.rs` submodule. They use no network and write only to
    temporary directories.
62. **End-to-end tests live in `tests/e2e/` of a package,** one module per scenario, named after it:
    `scenario_0007_summary.rs`. `tests/e2e/main.rs` declares every module; an undeclared one is
    silently skipped. They use only the built binary or the public API.
63. **Slow tests are marked `#[ignore = "slow"]`,** the only permitted reason to ignore a test.
    `make test` and `make e2e` skip them; the `-all` targets pass `--include-ignored`, and CI runs
    those before merge. When a target exceeds its budget, first make its slowest tests faster, then
    mark them until it fits.
64. **Doc examples on public items compile and run** under `make test-all`, which must not pass
    `--all-targets` because that skips them. Examples that cannot run use `no_run` or `text`, never
    `ignore`.

## CLIs

Every CLI app must provide these flags:

65. `--version` shows the version, commit, build date and time, and compiler version, like this:

    ```text
    $ jired --version
    jired 0.48.2
    commit:  5045061
    built:   2026-12-09T15:35:08Z
    rustc:   rustc 1.95.0 (59807616e 2026-04-14)
    ```

66. `--changelog` shows the changelog entry for the current version.
67. `--full-changelog` shows the full changelog.
68. `--verbose` enables detailed output.
69. `--json` switches to machine-readable output.
70. `--help` shows help for humans.
71. `--agents-help` shows the full spec for agents.
