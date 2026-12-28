# ADR-0002: Hierarchy representation: `Parent.md` + sibling `Parent/` dir (recommended) vs `Parent/index.md`

Status: accepted. Was Q2 of design 05.

The sibling model matches your attachment-dir example and keeps
leaf pages as plain files; the cost is that renaming a parent touches two paths (confed
`mv` handles both atomically).
*Decided as recommended:* `Parent.md` beside `Parent/`.
