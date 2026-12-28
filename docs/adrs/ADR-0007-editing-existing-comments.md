# ADR-0007: Editing existing comment bodies

Status: accepted. Was Q7 of design 05.

out of scope for v1 (only add/reply/resolve).
Confluence permits editing your *own* comments; supporting it means tracking comment
body dirtiness. Recommended: defer.
*Decided differently (0.6.0):* `confed comment edit <id> -m` and `comment rm` change a
comment on the server at once. Editing a body in the sidecar is still not tracked; the
next refresh overwrites it.
