# SCENARIO-0006: The Data Center client

Tests: `crates/confed-dc/tests/e2e/scenario_0006_data_center_client.rs`, run by `make e2e`.

1. A mocked server answers as REST v1 and as the web endpoints Data Center lacks an API for.
2. The client lists, reads, writes and moves pages, comments, attachments and spaces.

Expected: the requests Data Center takes are sent, and its answers become the types both flavors
share.
