# BACKLOG-0026: Doc comments on private items

Area: Conventions.

`docs/CONVENTIONS.md` rule 7 allows doc comments on public items only; 880 private ones
remain. `scripts/check_conventions.py` keeps the number from growing (`PRIVATE_DOCS`):
lower it as they go, moving any reason worth keeping to an ADR.
