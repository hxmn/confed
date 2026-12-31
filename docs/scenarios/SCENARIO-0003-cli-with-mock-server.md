# SCENARIO-0003: The CLI with a mock server

Tests: `crates/confed/tests/e2e/scenario_0003_cli_with_mock_server.rs`, run by `make e2e`.

1. The real `confed` binary runs in a temporary directory against a mocked HTTP server.
2. Commands run as a person and as an agent would: with and without `--json`, a terminal,
   credentials and `--yes`.

Expected: the documented exit codes, `--json` output that matches `docs/reference/json/`,
and no credential in any output.
