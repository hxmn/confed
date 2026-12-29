# CHOICE-0001: One error type in confed-core

**Status:** pending

**Question:** Rule 40 asks for one error enum per module or operation. `ConfedError` is one enum for all of
`confed-core`, and every exit code and `errors[].kind` is derived from its variants.

**Options:** split it into an enum per module, each mapped to an exit code at the edge; or keep it.

**Chosen:** keep it ([ADR-0020](../adrs/ADR-0020-one-error-contract.md)). Its variants are the exit-code
contract scripts depend on, not a list of what each module can fail with, and a split changes the
public API of a published crate.

**If changed:** each module of `confed-core` gets its own enum with a `From` into an exit-code type, in a breaking
release of its own.
