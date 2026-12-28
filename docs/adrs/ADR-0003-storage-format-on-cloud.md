# ADR-0003: Sync format on Cloud: storage vs ADF

Status: accepted. Was Q3 of design 05.

Recommended: **storage everywhere** — one converter, one merge-base format, DC parity.
Risk: Atlassian is ADF-first on Cloud; some new elements may round-trip poorly through
their storage representation. Mitigation: `confed-converter` is format-agnostic at the
block-map layer, so an ADF backend can be added in a later major phase.
*Checked on a live Cloud site, 2026-12-01:* storage works for content confed writes — the
fixture corpus round-trips under Cloud's normalisation (it adds `ac:macro-id`,
`ac:local-id`, `data-layout`, re-serializes `<br/>` as `<br />`), and a push with no change
saves no version. It drops the id of a page link written by id (`ri:content-id`), so
links go by title. Editor-authored content needed work: emoji (`ac:name="blue-star"` with
`ac:emoji-fallback`), numbered table rows, inline smart links, task ids, editor panels
(`containerLevel`), invisible characters as named entities, and page layouts (Cloud wraps
the whole body of a page with any layout section in `ac:layout`). With those fixed, a page
made in the editor's own format with every kind of element comes back, after an edit of
one paragraph, with every other element as the editor stored it (the live test
`editor_elements_survive_an_unrelated_edit`). Decision: keep storage format on Cloud; no
ADF backend for now.
