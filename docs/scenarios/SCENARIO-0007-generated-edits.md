# SCENARIO-0007: a block of a real page is edited

Somebody edits a block that Confluence wrote, not confed. The storage is generated with the
shapes that once went wrong: emphasis against punctuation, a panel whose body is one bold
paragraph, a bullet that starts with `[x]`, a heading that ends in `#`.

- The regenerated block keeps its text in the same elements. Attributes, whitespace and
  spellings Markdown normalizes may differ, and two runs of one emphasis may become one.
- With a word added to one block of a page, every other block keeps its storage bytes.
