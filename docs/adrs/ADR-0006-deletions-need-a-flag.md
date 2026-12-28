# ADR-0006: Deletions on push: skipped unless `--allow-delete` (recommended) vs symmetric with other changes

Status: accepted. Was Q6 of design 05.

Accidental `rm -rf` of a directory should not silently delete a
Confluence subtree. Cost: one extra flag when you really mean it.
*Decided as recommended:* `push --allow-delete`.
