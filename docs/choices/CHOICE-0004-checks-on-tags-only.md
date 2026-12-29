# CHOICE-0004: No checks on GitHub before a merge

**Status:** pending

**Question:** Rule 61 has CI run the `-all` targets before a merge. This repository checks a tagged commit only, by
an earlier decision (d61732b), and `main` is pushed to directly.

**Options:** run `ci.yml` on pull requests too; or keep it to tags.

**Chosen:** keep it to tags. The `-all` targets run there, before anything is released, and `make check` runs before
a push. Only the daily advisory check of rule 58 is new.

**If changed:** add `pull_request:` to the triggers of `.github/workflows/ci.yml`.
