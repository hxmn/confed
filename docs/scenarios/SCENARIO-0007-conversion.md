# SCENARIO-0007: Conversion

Tests: `crates/confed-converter/tests/e2e/scenario_0007_conversion.rs` and `scenario_0007_conversion/`, run by `make e2e`.

1. Pages are read from `fixtures/`, generated, or nested very deeply.
2. Each is converted to Markdown, edited or left as it is, and converted back.

Expected: the Markdown matches the snapshots, an unedited page comes back byte for byte, an
edit changes only its own block, and no input panics.
