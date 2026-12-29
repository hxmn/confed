# ADR-0020: One error type carries the exit code

Status: provisional ([CHOICE-0001](../choices/CHOICE-0001-one-error-type-in-core.md),
[CHOICE-0002](../choices/CHOICE-0002-typed-errors-in-commands.md))

Scripts and agents act on confed's exit codes, `errors[].code`, `errors[].kind` and hints.
`ConfedError` in `confed-core` is that contract: each variant is one way a command can end, and
`ConfedError::exit_code` maps every one of them. The sync engine and the command handlers both
return it, so a failure keeps its class from where it happens to the envelope.

The crates below it have errors of their own: `ApiError` for the clients, and `ConvertError`,
`SelectionError` and `SpanError` in the converter.

An error's `Display` says what failed. The cause stays in `source()`, and `full_message` joins
the two for the user; everything confed prints or stores for a person goes through it. The
variants that carry a hint, and `Network`, `Auth` and `Other`, hold the whole message as text,
since it is written for the user rather than wrapped around another error.
