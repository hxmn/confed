# SCENARIO-0073: Compare and export pages

Someone looks at what changed, in Markdown or in Confluence's own markup, and exports a page.

- `diff` works offline and is a success; only `--exit-code` turns a difference into exit 10. It counts
  new and deleted pages the way `status` does.
- `pull` keeps the markup Confluence stores in the page's sidecar. `diff --conf-format` compares that
  markup, one block per line, so a new paragraph is one added line.
- An HTML export carries the page's files beside it, where its relative links look for them, without
  confed's own sidecar files. A path that names no page is exit 6.
