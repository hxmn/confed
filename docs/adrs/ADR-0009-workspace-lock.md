# ADR-0009: Concurrent-writer protection

Status: accepted. Was Q9 of design 05.

advisory `.confed.lock` per directory
(recommended) — protects against two confed processes, not against editors writing
mid-push (mitigated by hashing at plan time and atomic temp-file writes).
*Decided as recommended:* an OS lock on `.confed.lock`.
