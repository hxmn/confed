# SCENARIO-0004: HTTP failures

Tests: `crates/confed-api/tests/e2e/scenario_0004_http_failures.rs`, run by `make e2e`.

1. A mocked server or its gateway answers with an error, too slowly, or not at all.
2. The shared HTTP client sends a request that is safe to repeat, and one that is not.

Expected: only requests that are safe to repeat are sent again, waits follow the server, and a
server that stops answering ends in an error.
