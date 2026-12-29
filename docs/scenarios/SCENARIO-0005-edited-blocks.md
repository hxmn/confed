# SCENARIO-0005: an edit rewrites only the blocks it touches

Somebody edits any set of paragraphs and headings of a page and pushes. The sets are drawn
at random over the fixture corpus, and a failure shrinks to the smallest set that breaks
the guarantee.

- Every edit lands in the new body exactly once.
- Every block outside the set keeps its storage bytes, in order (ADR-0016 §3).
