# ADR-0008: Multi-space in one directory

Status: accepted. Was Q8 of design 05.

not supported in v1 (one dir = one space).
Recommended: keep; `clone` makes per-space dirs cheap.
*Decided as recommended:* one directory per space. Instance roots
([design 07](../design/07-instance-roots.md)) group per-space workspaces under one root.
