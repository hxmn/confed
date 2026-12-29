# CHOICE-0002: Typed errors in the command handlers

**Status:** pending

**Question:** Rule 40 asks for `anyhow` in command handlers. The handlers live in the library `confed-cli`, and the
binary `confed` is one call to it.

**Options:** use `anyhow` in the handlers and downcast to find the exit code; or return `ConfedError`.

**Chosen:** return `ConfedError` ([ADR-0020](../adrs/ADR-0020-one-error-contract.md)). A downcast that misses would
quietly turn a documented exit code into 1.

**If changed:** the handlers return `anyhow::Result`, and `confed_cli::main` downcasts for the code, kind and hint.
