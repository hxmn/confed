# CHOICE-0003: The live tests are a target of their own

**Status:** pending

**Question:** Rules 60 and 61 put end-to-end tests in `tests/e2e/` and run them all with `make e2e-all`. The live
Cloud tests create and delete spaces on a real site.

**Options:** put them in `tests/e2e/`, where they skip without `CONFED_LIVE_CLOUD_*`; or in `tests/live/`.

**Chosen:** `tests/live/`, run by `make test-live-cloud`, and ignored as "slow". `make e2e-all` in a shell that has
the variables set must not start writing to a server, and these run one at a time.

**If changed:** move `tests/live/` under `tests/e2e/` and drop the target.
