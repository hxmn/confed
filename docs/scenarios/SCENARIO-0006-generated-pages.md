# SCENARIO-0006: pages no fixture contains

Storage and Markdown are generated from the ingredients of past bugs: void elements written
both ways, angle brackets and backslashes in text, entities, Cyrillic, nesting. The corpus
missed a bare `<br>` that blocked every push of its page, `Vec<T>` in prose sent up as an
unclosed element, and a heading that dropped its backslashes.

- Any storage renders, with a block map that describes it, and its Markdown converts back.
- A page nobody edited patches to itself byte for byte. A paragraph can be added to any page,
  whatever the blocks around it hold.
- Anything a person can type converts, and what it is stored as survives a trip down and
  back up, except for what nobody can see: runs of spaces, a break at the end of an element,
  an empty paragraph.

In the generated Markdown words stand apart, as people type them: glued emphasis tokens make
delimiter runs no renderer can invert. No line is only a break, and no heading holds one,
because those are dropped by design.
