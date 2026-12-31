# CHOICE-0001: Checks before merge

Status: pending

Question: `docs/CONVENTIONS.md` rule 63 has CI run the `-all` test targets before a merge, but
`AGENTS.md` says GitHub checks only a tagged commit. Which holds?

Options: run `ci.yml` on every push and pull request; or keep it for tags, with `make pre-push`
and `make pre-release` run by hand.

Chosen: keep it for tags. `AGENTS.md` states it as a deliberate rule of this repository, and
nothing is merged here: commits go straight to `main`.

If changed: add `push` and `pull_request` to the triggers in `.github/workflows/ci.yml`, and
change "Releasing" in `AGENTS.md`.
