# SCENARIO-0081: Build a site with MkDocs

Someone turns the pulled pages into a MkDocs site with `confed mkdocs`.

- `docs/` holds links to the pages, not copies, so a pull updates the site. The navigation follows the
  page tree, dependencies go through uv, and the build output stays out of git.
- A `docs/` that confed did not make is never removed. One that it made is rebuilt.
- Edited configuration is left alone unless `--force` is given.
