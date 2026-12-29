# BACKLOG-0029: Patching a page is quadratic in its blocks

Area: Sync and content.

`markdown_to_storage_patched` takes about 7 s for a page of 20,000 paragraphs. The likely
cause is `slice_lines`, which reads the text from the start for every block; an index of line
offsets, built once, would do.
