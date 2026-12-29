# SCENARIO-0008: nesting far deeper than anyone writes

A generated, imported or hostile page nests thousands of levels deep. The tests run on
threads whose stack is no larger than that of the async runtime's workers.

- Such storage is preserved verbatim in a fence that goes back up as it came, and the blocks
  around it render as usual. Up to the limit nothing changes.
- Such Markdown (quotes, lists, emphasis, `<details>`) is refused with the line it starts on.
- Thousands of lines that each start with an unclosed block tag still convert, every tag kept
  as text.
