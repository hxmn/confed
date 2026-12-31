# CHOICE-0002: One error type in confed-core

Status: pending

Question: `docs/CONVENTIONS.md` rule 42 wants one error enum per module or operation.
`confed-core` has one, `ConfedError`, for all its modules. Should it be split?

Options: an enum per module, each mapped to an exit code, a `kind` and a hint; or one enum
whose variants are the exit codes, as now.

Chosen: keep one. What callers and scripts act on is the exit code, the `kind` and the hint,
and `ConfedError` is where that contract is written and tested. An enum per module would
repeat the mapping about fifteen times, and no caller tells one module's failures from
another's. Its variants keep the underlying error as their source.

If changed: give each module of `confed-core` its own enum with `exit_code()`, `kind()` and
`hint()`, starting with `crossmove` and `sync::comment_push`, which build the most errors,
and make `ConfedError` a wrapper over them.
