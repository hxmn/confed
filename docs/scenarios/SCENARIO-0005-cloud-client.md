# SCENARIO-0005: The Cloud client

Tests: `crates/confed-cloud/tests/e2e/scenario_0005_cloud_client.rs`, run by `make e2e`.

1. A mocked server answers as REST v2, and v1 where Cloud still needs it.
2. The client lists, reads, writes and moves pages, comments, attachments and spaces.

Expected: the requests Cloud documents are sent, and its answers become the types both flavors
share.
