# Phase 11 — Fixes from the first live Confluence Cloud run

> **Archived 2026-12-05 — history, not a to-do list.** Done in 0.25.0, which also carries seven fixes the live Cloud suite found after the Status section below was written (8258b0c, 003fd60, a5eec14, f459b99, 6d1e70a, 2d2d039, 68dc0c6). Correction to that section: the L3 fix (`push -m` on a page create) was reverted in 77f70c0 before the release — Cloud's v2 create accepts the message and drops it — so L3 is open on both flavors. The WP13 docs items are all done. The live suite passed on 2026-12-01 (#119), though it does not re-run every repro here. What is left is in the backlog.
> Open work lives in [the backlog](../backlog/).

Depends on: everything shipped up to 0.24.4. Tracking: #119 (#111–#117).
Milestone: every finding below has a fix, an offline test that failed before it, and,
where the bug is Cloud behaviour the mock did not model, a `MockClient` change that makes
the mock behave like Cloud. A second live run of the scenarios in this file finds none of
them.

0.24.4 was run by hand against a throwaway Cloud site (space roles mode, one site-admin
account) on 2026-12-01. Of 78 findings, 8 are P0 (content lost or changed on the
server, or local work lost) and about 25 are P1. One further finding is not described
here; the maintainer holds it privately (see `SECURITY.md`, `AGENTS.md` "Security fixes").

Everything below uses stand-in data (`AGENTS.md`). Ids such as `1001` and keys such as
`DOCS` are placeholders: substitute what your own sandbox gives you.

## Status (2026-12-01)

Fixed, each with an offline test unless noted (one commit per finding, on
`phase-11-cloud-fixes`):

- **P0:** all — CONV-1, CM-4, CM-9, CM-11, TREE-2, CONV-2, CONV-3, CONV-5.
- **P1:** all — L11, CM-3, CM-20, CONV-4, CM-15/CM-14, CM-13, CM-7, CM-8, CM-5, SYNC-1,
  SYNC-5/TREE-9, SYNC-4, L1, TREE-3, TREE-4/TREE-5, L7, INST-8, INST-9.
- **P2:** all — L2/INST-10 (no `status` lint yet), INST-4, CM-10 (cause was CM-4), TREE-6,
  TREE-13, CONV-7, CONV-6, CM-16, CM-17, CM-18 (warning and docs; comment files are not
  downloaded), INST-6, CM-7, CM-12, CM-2, CM-6, SYNC-2, SYNC-3, TREE-7, TREE-8, TREE-10,
  TREE-11, L8, INST-7, INST-1, INST-2, INST-3.
- **P3:** TREE-12, SYNC-6, SYNC-7 (status only), SYNC-8, SYNC-9, SYNC-10, SYNC-11, CM-19,
  CM-21, CM-22, CONV-8, CONV-9, CONV-10, CONV-11 (titles only), L3 (Cloud only), L4, L5 (no
  test), L6, L9, L10; INST-5: export exit 6, search, `--role` not found, `--exclude`
  lists, discard messages, grantee kind, `user groups` kind, revoke of no role,
  `instance mv --before` alone, unfinished-move warning at the root, role names in plans.
- **WP13:** docs done; the `MockClient` checklist is covered by the mock changes above.

Still open: CONV-11 (tabs, a space after a line break), SYNC-7 (a hand move into another
page's folder as a parent change; sidecars following), INST-5 (`instance resume -q`, role
grant read-back, the three `doctor` items, an interrupted `instance mv --json`), L3 on Data
Center; the live re-run; the release.

## How to work this plan

- **One finding (or one root cause) per commit**, with its test in the same commit
  (`~/.claude/CLAUDE.md`, `AGENTS.md`). The release commit comes last.
- **Test first, offline.** Write the failing test, then fix. Where the bug comes from Cloud
  behaving differently from `MockClient` (marked **mock** below), change the mock in
  `crates/confed-api/src/mock.rs` to behave like Cloud *first*, so the scenario fails for
  the same reason it failed live. Scenario tests live in
  `crates/confed-core/tests/sync_scenarios.rs`; CLI-level ones in `crates/confed/tests/cli.rs`
  and `instance.rs`; wire-level Cloud tests in `crates/confed-cloud/tests/cloud.rs`
  (wiremock); converter cases as new fixtures in `crates/confed-converter/fixtures/`
  (`36-…` onwards) with golden snapshots (`tests/golden.rs`).
- **Code pointers** are from the 0.24.4 tree (`b0c1bde..ac1795f`); re-check them.
- **Docs**: every behaviour change updates `docs/commands.md`, `docs/format.md`,
  `docs/sync.md` or `docs/troubleshooting.md` where they describe it, and the generated
  agent contract (`crates/confed-core/src/agent_docs.rs`) if it is affected.
- **Release**: per `AGENTS.md`. Several fixes change on-disk layout or JSON fields; say so
  in `CHANGELOG.md`.
- Priority order: work packages are listed by severity. Inside a package, P0 first.

## Reproducing live

There is no live harness yet (#110). To repro a finding on a sandbox by hand:

```bash
export CONFED_BASE_URL=https://<site>.atlassian.net/wiki
export CONFED_USERNAME=<account e-mail>
export CONFED_TOKEN=<classic API token>
api() {  # api METHOD PATH [JSON]  — the "other user" and the independent checker
  curl -s -u "$CONFED_USERNAME:$CONFED_TOKEN" -X "$1" -H 'Accept: application/json' \
       -H 'X-Atlassian-Token: no-check' ${3:+-H 'Content-Type: application/json' --data "$3"} \
       "$CONFED_BASE_URL/$2"
}
confed space create CFT1 --name "confed test" -y      # #109: test spaces start with CFT
confed clone CFT1 ws --credential-store sqlite && cd ws
api GET "api/v2/pages/<id>?body-format=storage"         # what the server really holds
api GET "api/v2/pages/<id>?body-format=atlas_doc_format" # what the Cloud editor shows
```

An update as another user: `api PUT api/v2/pages/<id> '{"id":"<id>","status":"current",
"title":"…","body":{"representation":"storage","value":"…"},"version":{"number":<n+1>}}'`
(or `"representation":"atlas_doc_format"` with an ADF document serialized as a string,
which is how the Cloud editor stores content). Always check results through `api`, never
through confed alone: several bugs below are confed writing something wrong and reading its
own copy back as fine.

## What Cloud does that the mock does not (read this first)

These were all observed on the live site and explain most findings. Each should end up
modelled in `MockClient` (Cloud mode) with a test.

1. **Storage is converted to ADF and back.** Cloud stores ADF; storage is a rendering.
   `<ri:page ri:content-id="…"/>` is **stripped** to `<ri:page />` on write (v1 and v2);
   `ri:content-title` (+ `ri:space-key`) is kept. Cloud adds `ac:macro-id` to macros,
   re-serializes `<br/>` as `<br />`, reorders some macro parameters, adds
   `ri:version-at-save`, `ac:local-id`, `data-layout`, `data-table-width`.
2. **Changes that do not bump the page version:** adding/removing a **label**, creating an
   **inline comment** (the page's storage gains an `ac:inline-comment-marker` at the same
   version), attaching a file, a v1 `move`. Anything confed caches "per version" goes stale.
3. **Auth failures are not 401.** A wrong or revoked API token gets **403** `"Request rejected
   because caller cannot access Confluence"` on v1 and **404** on v2 routes (anonymous: 403).
   An unknown v2 route is **400** `INVALID_REQUEST_PARAMETER`, not 404.
4. **Comments API:** `POST api/v2/footer-comments` and `inline-comments` take exactly one of
   `pageId` / `parentCommentId` (sending both is 400). `GET api/v2/pages/{id}/footer-comments`
   and `/inline-comments` return **top-level comments only**; replies are at
   `api/v2/{footer|inline}-comments/{id}/children`. Footer comments can be resolved
   (`PUT api/v2/footer-comments/{id}` with `"resolved": true`). `textSelection` containing
   U+00A0 is refused with 400 `"Can not create inline comment"`; the same text with U+0020
   works.
5. **Attachments:** a multipart part without `Content-Type` is accepted by
   `POST rest/api/content/{page}/child/attachment` (stored as `application/octet-stream`)
   but refused with **415** by `…/child/attachment/{att}/data` (new version). A part with any
   `Content-Type` works, and Cloud sniffs the real type.
6. **Placement:** `POST api/v2/pages` without `parentId` creates the page **under the space
   home page**. Pages can sit under folders, whiteboards, databases and embeds; v2 listings
   give them `parentType` other than `page`. A page's siblings at the top level include the
   home page and the folders' children only in confed's model, not on the server.
7. **Emoji** are `<ac:emoticon ac:name="blue-star" ac:emoji-shortname=":smile:"
   ac:emoji-id="1f604" ac:emoji-fallback="😄"/>`: `ac:name` is a legacy placeholder.
8. **Panels made in the editor** carry `<ac:parameter ac:name="containerLevel">…`; a page
   with any layout section has its **whole** body wrapped in `ac:layout`. Tables with
   numbered rows have a leading `<td class="numberingColumn">N</td>` per row. Task items
   carry `ac:task-id`/uuid that Cloud does **not** reassign when missing.
9. **Labels** with a space are split into two labels; labels are lowercased.
10. **Archived pages** drop out of `api/v2/spaces/{id}/pages?status=current`; a direct GET
    still answers with `status: archived`.
11. The v1 `rest/api/content*` and `rest/api/space` routes answer with
    `Deprecation: Wed, 1 Mar 2023` and `Warning: 299 "Deprecated API, will be removed on Mon,
    31 Mar 2025"`, and are still served. `api/v2/pages/{id}/inline-comments` warns that the
    kebab-case `inline-marker-ref`/`inline-original-selection` are deprecated (confed already
    reads the camelCase names).

---

## WP1 — Page links on Cloud (P0)

### CONV-1 / CM-1 — an edited block's page links are destroyed on the server  **P0, mock**

- **Symptom:** editing any paragraph (page body or comment body) that contains a link to a
  page in the workspace uploads `<ac:link><ri:page ri:content-id="1002"/>…</ac:link>`. Cloud
  stores `<ri:page />`: the link **and its text** are gone in the editor (ADF shows the
  paragraph without them). Existing by-title links in the edited paragraph are rewritten to
  the id form and lost the same way. `status` stays clean; a fresh clone renders
  `[text](…/display/KEY/)`.
- **Repro (live):** two pages `Link Target` and `Notes` in one space; append
  `See [the target](<Link Target.md>).` to `Notes.md`; `confed push`; `api GET
  api/v2/pages/<Notes>?body-format=storage` shows `<ri:page />`.
- **Cause:** `crates/confed-core/src/sync/convert.rs:129` sets `links_by_title` only for
  Data Center; `crates/confed-converter/src/to_storage.rs:633-647` then emits
  `ri:content-id`. The premise documented at `crates/confed-converter/src/lib.rs:155`
  ("Cloud takes `ri:content-id`") is false.
- **Fix:** write page links by title on both flavors (`ri:content-title`, plus `ri:space-key`
  when the target is in another space). Remove or invert the flag; correct the doc comment.
  Comment bodies go through the same option (`comment_push.rs`).
- **Mock:** Cloud-mode `MockClient` strips `ri:content-id` from `ri:page` on every body
  write (page, comment), exactly as Cloud does.
- **Tests:** scenario (Cloud): edit a paragraph with a page link, push, the mock's stored
  body still has a resolvable link; same for `comment add` with `[x](Other.md)`. Converter
  unit test: Cloud options produce the title form.
- **Done when:** both scenarios pass; `docs/format.md` "links to pages in this workspace"
  says what is written per flavor.

### L11 — a `%20`-encoded link to an existing page is not recognised  **P1**

- **Symptom:** `[Onboarding](Team%20Handbook/Onboarding.md)` — what most Markdown editors
  write — goes up as a raw `<a href="Team%20Handbook/Onboarding.md">`, broken in Confluence;
  only `[…](<Team Handbook/Onboarding.md>)` becomes an `ac:link`. No warning.
- **Fix:** percent-decode the link destination before resolving it against the workspace (and
  against the sidecar for attachments — see CM-13 for the `#` case). Keep encoded and
  angle-bracket forms equivalent.
- **Tests:** converter/sync test with `%20`, `%C3%A9`, and the `<…>` form all resolving to
  the same page.

### L2 / INST-10 — unresolved relative `.md` links go up raw, silently  **P2**

- **Symptom:** a relative `.md` link whose target is not (yet) a page uploads as
  `<a href="x.md">`; two new pages linking to each other in one push lose their links
  (the target has no id when the first is created). `status` stays clean afterwards.
- **Fix:** (a) in `push`, create pages first, then run a second pass that re-renders and
  updates bodies whose links resolve now (one extra version only for those pages); (b) a
  relative `.md` link that still resolves to nothing is a **warning** in `push` and
  `push --dry-run` (and in `status`, as a lint), naming the file and the link.
- **Tests:** scenario: `Pair A` ↔ `Pair B` created in one push → both bodies on the mock
  carry page links; a link to `Missing.md` → warning, exit 0.

### INST-4 — after a renaming cross-space move, linking pages show an absolute URL  **P2**

- **Symptom:** `instance mv … --title-map` (or `--on-conflict suffix`) into a space where a
  page links to the moved page: the server rewrites the link, confed re-renders the linking
  page before it knows the moved page's new title, so the file shows
  `[Beta Renamed](…/display/DOCS/Beta%20Renamed)` instead of `[Beta Renamed](<Beta Renamed.md>)`
  (what a fresh clone shows). `status` clean.
- **Cause (likely):** `crates/confed-core/src/crossmove.rs` `settle()` runs
  `take_in_silent_changes` on linking pages before the closing pull records the moved page.
- **Fix:** record the moved pages in the destination first, then re-render linking pages.
- **Test:** `crates/confed-core/tests/cross_space.rs`: move with a title map into a space with
  a linking page; the linking file has the relative link.

---

## WP2 — Inline-comment markers (P0)

Background: ADR-0017 §6. Answers from the live run, to record in
`docs/adrs/ADR-0017-inline-comment-marks.md` §11 (and check off its Q1/Q2):

- **Q1:** yes — Cloud keeps an `ac:inline-comment-marker` that confed re-inserts into a
  regenerated block; the thread stays `open` (checked on a confed-created page and an
  ADF-authored one). But confed only re-inserts markers it has in the file (CM-4, CM-9, CM-10).
- **Q2:** no — creating an inline comment (via confed or REST) does not bump the page version
  on Cloud. The storage gains the marker at the same version.

### CM-4 — any push strips markers others added since the body was downloaded  **P0, mock**

- **Symptom:** someone adds an inline comment in the browser. The page version does not move,
  so confed's base storage (keyed by version) never gains the marker. `pull` re-reads the
  *comments* (and may even write the `<!--c …-->` mark into the file) but not the body. The
  next push — of **any** edit on that page — sends the stale bytes for untouched blocks and
  regenerates edited ones: the other person's marker is gone, the comment is orphaned on the
  server. confed shows it as `placed`.
- **Repro (live):** page with a heading `Heading five`; `api POST api/v2/inline-comments
  '{"pageId":"<id>","body":{"representation":"storage","value":"<p>Is this right?</p>"},
  "inlineCommentProperties":{"textSelection":"Heading five","textSelectionMatchCount":1,
  "textSelectionMatchIndex":0}}'`; `confed pull` (reports nothing or `ops:["comments"]`);
  edit an unrelated paragraph; `confed push`; the `<h5>` on the server has no marker.
- **Cause:** `crates/confed-core/src/sync/push.rs:1235-1238` builds from
  `base_record.storage_body`; the pull `comments` op never refreshes it. ADR-0017 §6 step 4
  names this gap ("markers added by other people … are not detected").
- **Fix (both, belt and braces):**
  1. `fetch`/`pull`: when a page's comment set changed (`comments_changed`, or any new inline
     comment id) re-download the body **at the same version** and replace the base storage,
     block map and `storage.xml` if it differs. No version change, no `Modified`.
  2. `push`: immediately before building a page's upload, `GET` its current storage (it is one
     request and the push already GETs for version checks); if the version equals the base
     but the bytes differ only by `ac:inline-comment-marker` elements, rebase onto the
     server's bytes (refresh base, re-diff). Never upload a body that drops a marker ref the
     server has, unless the marked text itself was deleted locally (that is the orphan case,
     already warned).
- **Mock:** Cloud mode: `add_inline_comment` inserts the marker into the stored body without a
  version bump (as Cloud does); a "remote user adds inline comment" helper for scenarios.
- **Tests:** scenario: remote inline comment on an untouched block → local edit elsewhere →
  push → marker still in the mock's body. Same with no fetch in between (push-time guard).
- **Done when:** both tests pass; ADR-0017 §6 step 4 and `docs/sync.md` describe the refresh.

### CM-9 — `comments.marks off` / `pull --no-comments` make push delete markers  **P0**

- **Symptom:** with marks off (or after one `pull --no-comments`), editing a commented
  paragraph uploads it without its marker. No warning, even in `--dry-run`.
- **Cause:** push only knows where a marker goes from `<!--c ID-->` in the file.
- **Fix:** marks are a display layer: when building a regenerated block, place markers from
  the comment records (stored anchor text + occurrence + context, as pull does when it writes
  marks) for every open inline comment whose ref the base block carried, whether or not the
  file shows a mark. If it cannot be placed, it is an orphan: warn (dry run too), as for
  deleted text.
- **Tests:** scenario with `comments.marks off`: edit the paragraph → marker kept; delete the
  text → warning, marker dropped.

### CM-10 — after `pull --no-comments`, a comment spanning formatting is never placed again  **P2**

- **Symptom:** a comment on `has **bold words inside** and a [link](…)` loses its stored
  anchor formatting (`anchor="has bold words inside and a link"`) after one
  `pull --no-comments`; afterwards it is neither placed nor orphaned, and CM-9 drops its marker
  on the next edit. A fresh clone places it fine.
- **Fix:** `--no-comments` must not rewrite stored anchors; or re-derive the anchor from the
  server's marker on the next pull with comments on.
- **Test:** scenario: comment across `**bold**`, `pull --no-comments`, `pull` → mark placed.

### CM-3 — a comment that starts a line loses its first character on the server  **P1**

- **Symptom:** marks never open at a line start, so confed writes `- s<!--c 7-->econd item<!--/c 7-->`.
  When that block is regenerated, push writes the marker where the mark is: the server now
  highlights `econd item`.
- **Cause:** `crates/confed-converter/src/to_storage.rs` `mark()` (~485) uses the mark's
  offset; `marks::intended_start` (`crates/confed-converter/src/marks.rs:634`) is applied only
  to `new` drafts (`crates/confed-core/src/sync/inline_marks.rs:104`).
- **Fix:** apply `intended_start` to numeric marks too when building storage.
- **Test:** converter test: list item / paragraph / panel line with a mark stepped in → marker
  covers the whole word.

### CM-20 — deleting the commented occurrence moves the comment to another occurrence  **P1**

- **Symptom:** comment on the 2nd `Gamma delta`; delete that sentence; push (no orphan
  warning); pull re-places the comment on the 1st occurrence (`placed`), and the next edit
  writes the marker there on the server.
- **Fix:** re-anchoring (`crates/confed-core/src/reanchor.rs`) must use the stored occurrence
  and context-before/after; when the anchored occurrence is gone, the comment is orphaned
  (and push warns), never moved to another occurrence.
- **Test:** reanchor unit test + scenario.

### CM-11 — a body-mark inline draft is posted twice after a lost answer  **P0**

- **Symptom:** `<!--c new …-->` drafts have no journal. Kill `confed push` after the
  `POST api/v2/inline-comments` was sent (or lose the connection): the next push posts it
  again. Two kills gave three identical comments. Sidecar drafts are protected.
- **Cause:** `crates/confed-core/src/sync/comment_push.rs:690-708` (body drafts: no journal,
  no `find_lost_comment`) vs `:223-245` (sidecar drafts).
- **Fix:** journal body drafts like sidecar drafts (`pending_comment:…` before the POST) and
  run `find_lost_comment` (`comment_push.rs:189`) on retry; on a match, adopt the id and
  rewrite the mark.
- **Test:** `crates/confed-core/tests/interrupt.rs`-style test: the mock commits the POST and
  then fails the response; rerun posts nothing; file carries the id.

---

## WP3 — File names (P0)

### TREE-2 — a server rename onto a sibling's filename overwrites the sibling's file  **P0**

- **Symptom:** siblings `Q3-Q4` (pulled, with an unpushed local edit) and `Planning`.
  Someone renames `Planning` to `Q3/Q4` (slug `Q3-Q4`). `pull` exits 0 and moves
  `Planning.md` → `Q3-Q4.md` **over the sibling's file**: the local edit is gone, the sibling
  shows `Deleted locally`, and `push --allow-delete` would delete it on the server. Without
  local edits the untouched sibling is renamed `Q3-Q4~xxxxxx.md` — contradicting
  `docs/format.md` ("A filename already on disk wins … a new sibling can never steal a name").
  Variants seen: `trailing space.` onto `trailing space.md`, `Plan.` onto `Plan.md`,
  `back\slash` → `untitled.` onto `untitled.md`.
- **Cause:** `crates/confed-core/src/paths.rs:32` `plan_from_records` pins an existing slug
  only when it differs from `slugify(base title)`, so a file whose name equals its slug is
  re-allocated by server position; pull then writes to the planned path without checking that
  another tracked page's file is there.
- **Fix:** (1) every tracked page's existing path is reserved before any allocation,
  unconditionally; the renamed/new page gets the `~suffix`. (2) Defence in depth: the pull
  writer refuses to write a page to a path that holds another tracked page's file (or any
  file with local changes) and reports it as a blocked item instead of overwriting.
- **Tests:** `paths.rs` unit tests (rename onto sibling slug, case-only, NFD, trailing dot);
  scenario with a local edit on the sibling: edit survives, renamed page gets `~suffix`.

### TREE-6 — a new page whose slug equals a sibling's file never arrives; the sibling is duplicated  **P1**

- **Symptom:** a new server page `nul-page` placed before the existing `nul` (file
  `nul-page.md`): pull copies the sibling to `nul-page~xxxxxx.md` but leaves the old file,
  refuses to write the new page over it with a false "saved while this pull ran" warning, and
  repeats that forever. Two files carry one `page_id`. `pull --reset` repairs.
- **Fix:** same reservation as TREE-2; a move must remove the old file (rename, not copy).
- **Test:** scenario: new sibling sorting first with a colliding slug.

### TREE-13 — Windows device names with an extension are not escaped  **P2**

- **Symptom:** `CON.txt` → `CON.txt.md`, `aux.tar.gz` → `aux.tar.gz.md` — invalid on Windows
  (the device name is reserved with any extension). `docs/format.md` promises device names get
  `-page`.
- **Fix:** `crates/confed-core/src/slug.rs` checks the part before the first dot,
  case-insensitively (`CON.txt` → `CON-page.txt`).
- **Test:** slug unit tests for `CON.txt`, `aux.tar.gz`, `Com1.md`, `nul.`.

---

## WP4 — Converter and Cloud-authored content

### CONV-2 — Cloud emoji become 💙, and an edit writes 💙 to the server  **P0**

- **Symptom:** `<ac:emoticon ac:name="blue-star" ac:emoji-shortname=":smile:"
  ac:emoji-id="1f604" ac:emoji-fallback="😄"/>` renders as 💙; editing the paragraph uploads
  the text 💙 (emoji node gone). Custom emoji (`ac:emoji-id` = uuid) likewise. A legacy
  `<ac:emoticon ac:name="smile"/>` comes back as text 🙂, not an emoticon.
- **Cause:** `crates/confed-converter/src/macros.rs:106` maps by `ac:name` only.
- **Fix:** render `ac:emoji-fallback` (else the code point from `ac:emoji-id`). Make the block
  round-trip: keep the original emoticon element for an unchanged emoji in an edited block
  (inline preservation by position, as markers are), or, if that is not feasible, fence any
  block containing an emoticon whose `ac:name` is `blue-star` or which has `ac:emoji-id`
  (data-safe, less readable). Custom emoji with no Unicode fallback: fence.
- **Tests:** new fixture `36-cloud-emoji.xml` (standard, atlassian, custom); patch test: edit
  the paragraph, the emoticon elements come back intact.

### CONV-3 — `&zwnj;`/`&zwj;` become visible text; `&shy;` is deleted  **P0**

- **Symptom:** Cloud writes U+200C/U+200D/U+00AD as named entities. Pull shows `\&zwnj;`;
  an edit uploads `&amp;zwnj;` (visible "&zwnj;"); `&shy;` disappears.
- **Cause:** `crates/confed-converter/src/dom.rs:334` `NAMED_ENTITIES` lacks `zwnj`/`zwj` and
  maps `shy` to `""`.
- **Fix:** add the full HTML5 named-entity table (or at least `zwnj`, `zwj`, `shy`, `lrm`,
  `rlm`, `thinsp`, `ensp`, `emsp`, `NoBreak`, `ZeroWidthSpace`), mapping to the character;
  `docs/format.md` already promises "expanded to the character".
- **Tests:** fixture `37-invisible-entities.xml`; property: no `&amp;<name>;` appears in
  output for any known entity.

### CONV-5 — numbered-rows tables: an edited row gets the number as a real cell  **P0**

- **Symptom:** Cloud stores numbered rows as `<td class="numberingColumn">2</td>` before each
  row's cells. Pull renders the number as a first column; editing a row uploads
  `<td><p>2</p></td>…` — a ragged table, the row header demoted; editing the first row turns
  data cells into headers.
- **Fix:** treat `numberingColumn` cells as presentation: drop them from the Markdown and
  re-insert them (from the base row) when patching a row; or fence tables that have them.
  The row-level patcher must keep the base row's cell kinds (`th`/`td`).
- **Tests:** fixture `38-numbered-rows.xml`; patch test editing row 1 and row 2.

### CONV-4 — inline smart links become plain links when their paragraph is edited  **P1**

- **Symptom:** `<a href="…" data-card-appearance="inline">` renders as a normal link;
  editing the paragraph drops the attribute (inline card → plain URL). Not listed in losses.
- **Fix:** keep `data-card-appearance` (e.g. render as `[url](url "card:inline")` or an
  equivalent marker, or fence the paragraph); list it in `losses` if dropped.
- **Test:** fixture with inline/block/embed cards; patch test.

### CONV-7 — a toggled task loses its id (`localId: null`)  **P2**

- **Symptom:** `- [ ] Task three` → `- [x]`, push: the task goes up without `ac:task-id`;
  Cloud keeps it as `localId: null` (not tracked by Cloud task reports). Docs claim the server
  reassigns ids — not on Cloud.
- **Fix:** when a task item's text or status changes, keep its `ac:task-id`/uuid from the base
  item (lists are patched item by item already).
- **Test:** patch test toggling a task; ids kept.

### CONV-6 — a page with one layout section is one big fence; Cloud panels never become alerts  **P2**

- **Symptom:** Cloud wraps the whole body of any page with a layout in `ac:layout`; confed
  fences `ac:layout`, so the whole page is uneditable as Markdown. Editor-made panels carry
  `containerLevel`, so they are fenced instead of `> [!NOTE]`.
- **Fix:** (a) for `ac:layout` with fixed-width single-cell sections, render the cell
  contents as ordinary Markdown blocks with a light section separator and patch per block;
  keep real multi-column sections fenced. (b) Ignore (but preserve on patch) the
  `containerLevel` parameter on panel macros, so they map to alerts.
- **Tests:** fixtures for a mixed layout page and an editor panel; patch round trip keeps
  `ac:layout` structure and `containerLevel`.

### CONV-8 — `push --dry-run` "losses" over- and under-report  **P3**

- Over: a table row edit warns "column widths" though the patcher keeps the `colgroup`.
- Under: none of CONV-1/2/3/4/5, a cell's `data-highlight-colour`, a link `title` are listed.
- **Fix:** compute losses from the actual patch (compare the patched block's storage with the
  base block's) rather than from a static list.

### CONV-9 — an untouched fence re-uploaded after Cloud reordered its parameters  **P3, intermittent**

- Seen once: after a push, Cloud reordered a panel's `ac:parameter`s; `storage.xml` had the
  new order but the fence kept the old one, so the next push treated the fence as edited and
  uploaded it with layout whitespace. Content unchanged.
- **Fix:** after every push, re-read the server body (already done for markers) and refresh
  the fence text from it when only attribute/parameter order differs.

### CONV-10 — `diff --conf-format` prints the whole body as one changed line  **P3**

- **Fix:** diff the laid-out storage (the `storage.xml` pretty form), not the raw one-line body.

### CONV-11 — small Markdown → storage losses  **P3**

- Image and link titles (`![a](u "t")`, `[d]: u "t"`) are dropped (the README says `ac:title`
  is mapped); literal tabs in storage text render as spaces; a space after `<br />` is lost.
- **Fix/test:** map titles both ways; keep tabs (escape or entity); keep the space (`&#32;` or
  nbsp-safe handling). Fixture tests.

---

## WP5 — Attachments

### CM-15 / CM-14 — attachments cannot be updated (415); uploads have no type  **P1, mock**

- **Symptom:** every new version of a non-empty attachment fails:
  `POST rest/api/content/{page}/child/attachment/{att}/data` → 415. First uploads succeed but
  are stored as `application/octet-stream` (no previews/thumbnails).
- **Cause:** `crates/confed-api/src/http.rs:886` builds the multipart part with
  `Part::stream_with_length(...).file_name(...)` and no `.mime_str(...)`.
- **Fix:** set the part's content type from the file extension (`mime_guess`, or a small
  table), falling back to `application/octet-stream` explicitly.
- **Mock / wiremock:** `crates/confed-cloud/tests/cloud.rs`: the `/data` route requires a
  `Content-Type` on the file part (415 otherwise).
- **Tests:** wiremock test for create and update; scenario: change an attachment, push, new
  version on the mock.

### CM-13 — an attachment name with `#` becomes a broken link  **P1**

- **Symptom:** `report #1.txt`: pull writes `[report](<.Page/report #1.txt>)`; push parses `#`
  as a fragment and sends `<ac:link ac:anchor="1.txt"><ri:attachment ri:filename="report "/>`.
  A correct link made in Confluence is corrupted by the first edit of its paragraph.
- **Fix:** pull writes sidecar paths percent-encoded where Markdown needs it (`%23`, `%25`,
  spaces inside `<…>`); push treats a destination inside the sidecar as a file name
  (percent-decode, no fragment split). Shares the decoding with L11.
- **Test:** converter round trip for `#`, `%`, `(`, `)`, spaces, Cyrillic.

### CM-16 — `status` ignores attachments waiting to be pushed  **P2**

- **Symptom:** a changed or new sidecar file: `status` says "Everything is in sync",
  `--exit-code` 0; `push --dry-run` uploads it.
- **Fix:** `status` reports attachment changes per page (`M` with `attachments` detail, and a
  count in JSON), and `--exit-code` returns 10.

### CM-17 — `attach --rm X --push` also runs other staged deletions  **P2**

- **Fix:** with `--rm … --push`, delete exactly the named attachment; leave other staged
  deletions for `push --allow-delete`. Test: two staged, one `--rm --push`.

### CM-18 — a file uploaded into a comment is never downloaded; the warning says it is missing  **P2**

- Cloud stores it on the comment (`container.type: comment`). confed lists only page
  attachments and warns "not among the page's attachments".
- **Fix:** list attachments of comments that reference files
  (`rest/api/content/{comment}/child/attachment`), download them into the sidecar (or a
  `comments/` subfolder), and fix the link in `comments.md`; reword the warning otherwise.
- `docs/sync.md` claims a file dropped into a comment is stored on the page: correct it.

### CM-19 — `export --format html`: broken image paths, unescaped `%`/`#`  **P3**

- **Fix:** copy each exported page's referenced sidecar files next to the HTML (or embed),
  and percent-encode hrefs.

### CM-22 — `attachments_uploaded` paths are workspace-relative; docs say sidecar-relative  **P3**

- Decide one, fix the other (the JSON schema too).

### INST-6 — `instance remove --delete-files` refuses any workspace with attachments  **P2**

- **Cause:** `crates/confed-cli/src/commands/instance/setup.rs` `remove()` treats every entry of
  `diff_attachments` as unpushed, but it returns `AttachmentAction::Unchanged` too.
- **Fix:** ignore `Unchanged`. **Test:** remove a clean workspace with attachments.

---

## WP6 — Comments API on Cloud

### CM-7 — replies cannot be posted on Cloud  **P1, mock**

- **Symptom:** every reply (`comment reply`, sidecar `reply-to=`) → 400 "Must specify one and
  only one of … pageId … or parentCommentId". `comment reply --push` exits 0 with a warning.
- **Cause:** `crates/confed-cloud/src/lib.rs:547-556` sends `pageId` always; inline replies go
  to `footer-comments`.
- **Fix:** reply = `parentCommentId` only, to `inline-comments` for inline threads and
  `footer-comments` for footer threads. `comment reply --push` that posted nothing exits 8
  (or the code of the failure), not 0.
- **Mock:** Cloud mode refuses a comment POST with both fields.

### CM-8 — replies are never read  **P1, mock**

- **Symptom:** `comments.md`, `comment list`, mark previews `(+N)` and `comments_changed`
  never show replies; `comment rm <parent>` leaves the server replies behind.
- **Cause:** `crates/confed-cloud/src/lib.rs:513-534` reads only
  `api/v2/pages/{id}/{footer|inline}-comments`, which are top-level only on Cloud.
- **Fix:** for each top-level comment with children, read
  `api/v2/{footer|inline}-comments/{id}/children` (paginated, recursive for footer). Keep the
  request count bounded (only when the listing says it has children, if the API exposes that;
  otherwise one request per thread). `comment rm` deletes replies first.
- **Mock:** Cloud mode lists top-level only and serves `/children`.

### CM-5 — inline comment on text with a non-breaking space fails with a bare 400  **P1**

- **Cause:** `crates/confed-converter/src/selection.rs:84-86` sends U+00A0 (correct for DC
  9.5.4); Cloud only matches U+0020.
- **Fix:** on Cloud, normalise U+00A0 → U+0020 in `textSelection` (match counting must use the
  same normalisation). Map a 400 "Can not create inline comment" to a clear error naming the
  page and the anchor text.
- **Test:** wiremock: the Cloud route refuses U+00A0.

### CM-12 — resolving a footer comment fails on Cloud and then fails every push  **P2**

- **Cause:** `crates/confed-cloud/src/lib.rs:594` `resolve_comment` only uses
  `api/v2/inline-comments/{id}`.
- **Fix:** use `api/v2/footer-comments/{id}` for footer comments (Cloud supports it); the docs'
  footer restriction is Data Center only. A queued resolve that fails is reported once and
  shown by `status`, not retried silently forever.

### CM-2 — comments with a mention or page link are shown as a raw `confluence` fence  **P2**

- **Cause:** `crates/confed-core/src/sync/fetch.rs:356` uses `storage_fragment_to_markdown`
  (`crates/confed-converter/src/lib.rs:288`) with default options: no users, titles, base URL.
- **Fix:** convert comment bodies with the page's conversion context (same as the body).

### CM-6 — one refused draft makes `push` return `result: null`, exit 1  **P2**

- **Fix:** a refused comment goes to `result.failed`/`errors`, exit 8, and the rest of the
  result (pushed pages, comments added) is still reported.

### CM-21 — draft and placement line numbers count from the end of the frontmatter  **P3**

- **Fix:** add the frontmatter's line count everywhere a body line is reported.

---

## WP7 — Labels change without a version (P1)

### SYNC-1 — label changes on the server never reach the workspace  **P1, mock**

- **Symptom:** a label added/removed in Confluence: `status --fetch`, `diff --remote`,
  `pull <page>`, `pull --page`, `pull --reset` all report nothing; it arrives only with a later
  body change. (Push sends a label diff against base, so a server-only label is not deleted.)
- **Fix:** `fetch` reads labels for every page in the listing whose labels can have changed:
  cheapest is one CQL query per fetch for label changes since the last check if Cloud supports
  it; otherwise read labels in bulk (`api/v2/spaces/{id}/pages` can't include labels — check
  `api/v2/labels/{id}/pages` or per-page `api/v2/pages/{id}/labels` for pages named /
  `--force` / `--reset`, mirroring how comments and attachments are re-checked). At minimum,
  named pulls, `--force` and `--reset` re-read labels, and `status` compares remote labels.
- **Mock:** Cloud mode: label writes do not bump the version.
- **Tests:** scenario: remote label add → `status --fetch` shows `B` (or a labels detail) →
  `pull` writes it.

### SYNC-2 — a label with a space is split by Cloud; the file keeps the original  **P2**

- **Fix:** refuse labels containing whitespace before sending (exit 2, naming the label and the
  file), as Confluence cannot store them; after any label write, write back what the server
  holds (as already done for lowercasing).

### SYNC-8 — a labels-only dry run announces a body op and a new version  **P3**

- **Symptom:** dry run: `ops ["body","labels"]`, `to_version n+1`; the real push sends an
  unchanged-body `PUT` (Cloud ignores it) and reports `body` too.
- **Fix:** don't `PUT` an unchanged body; report only `labels`; `to_version` unchanged.

---

## WP8 — Pull scope and blocked pulls

### SYNC-5 / TREE-9 — one page removed on the server with local edits blocks every pull, unnamed  **P1**

- **Symptom:** a page deleted, trashed, or moved to another space while it has local edits:
  every unscoped pull exits 7 "1 page(s) have local changes…", the JSON `result` is null, no
  page is named, other pages are not pulled, the hint "push your changes first" does nothing
  (push has nothing to send). Even after deleting the file by hand the pull stays blocked.
  Only `pull --force --page <id>` clears it.
- **Cause:** `crates/confed-core/src/sync/pull.rs:188` `decide_pull` blocks on
  `status.local_dirty` (true for a missing file); the blocked list (`outcome.skipped_dirty`)
  is dropped when pull returns the error (`pull.rs:392-400`).
- **Fix:** (1) list blocked pages (path, id, why: trashed/deleted/now in space X) in the error
  and in `result`; (2) pull everything else; (3) a page whose file is gone and whose remote is
  gone is simply forgotten; (4) offer a real way out in the hint: keep the text as a new page
  (`confed rm --keep-local` semantics, or "move it to a new file"), or `pull --force <path>`.
- **Tests:** scenarios for delete, trash, cross-space move with a local edit.

### SYNC-4 — `pull <old path>` after a server rename/move does nothing  **P1**

- **Symptom:** `pull "Home/Delta.md"` after `Delta` was renamed on the server: "Already up to
  date", exit 0; status shows `B` for that path.
- **Cause:** `pull.rs:346-354` accepts the old local path in the "matches something" check;
  `in_scope` (`pull.rs:967-981`) compares only with the new placement path.
- **Fix:** `in_scope` matches the page's current local path as well as its planned path.
- **Test:** scenario: rename remote, pull by the old path → file moved and updated.

### SYNC-3 — `pull` exits 0 while a page is still conflicted  **P2**

- `docs/commands.md:142`: pull exits 4 whenever a page is conflicted. Only the pull that
  creates the conflict does. **Fix:** exit 4 (and list `conflicted`) while any in-scope page
  is conflicted.

### TREE-7 — archived pages stay live in existing workspaces  **P2, mock**

- **Symptom:** an archived page drops out of the listing; the vanished check sees `archived`
  and keeps it as `status: current`; push fails with a raw 404; a fresh clone does not have it.
- **Cause:** `crates/confed-core/src/sync/fetch.rs` ~561.
- **Fix:** record `status: archived`; treat it like a removed page for pull (remove when
  clean, block-with-name when dirty), or keep it read-only and make push refuse it with a
  clear message. Pick the behaviour a fresh clone implies (it is absent there): remove.
- **Mock:** Cloud mode: archived pages vanish from the current listing.

### TREE-8 — `mv --position N --push` counts from the last fetch's order  **P2**

- **Fix:** list the siblings from the server (`api/v2/pages/{parent}/children` or the space
  listing filtered by parent) when resolving `--position`, ignoring archived ones; record the
  new position after each reorder.

### TREE-10 — pages that leave a `--root`/`--label` scope stay as frozen copies  **P2**

- **Cause:** `fetch.rs` ~553: tracked pages not in the scoped listing fall into the vanished
  check, which finds them current and keeps them.
- **Fix:** a page that left the scope gets a `left_scope` state (reported by status), and pull
  removes its file when clean (blocks with its name when dirty).

### TREE-11 — `clone --root` leaves out pages in a folder under the root  **P2**

- **Cause:** `fetch.rs:464` `scoped_ids` walks `parent_id`; folder parents are dropped in
  `crates/confed-cloud/src/v2.rs` `summary`.
- **Fix:** keep the container parent id (and kind) on the summary and walk through containers
  when computing the scope; the "under a folder" warning lists only in-scope pages.

---

## WP9 — Moves, parents and placement

### L1 — a page created with no parent lands under the home page; the file stays at the root  **P1**

- **Symptom:** `confed new X` at the workspace root, push: Cloud puts it under the home page
  (v2 without `parentId`). Dry run said "parent: none"; the file stays at the root; the next
  pull moves it silently.
- **Fix:** after a create, read the parent from the server's answer and record it (and move
  the file in the same push, as pull would). Better: decide explicitly — on Cloud, a page at
  the workspace root is created with `?root-level=true` (v2 supports `root-level` on create),
  so it is a real top-level page as the file layout says; document the choice. Dry run must
  name the parent it will use.
- **Test:** wiremock: create without parent, server answers with the home page as parent →
  file moved and base parent recorded.

### TREE-3 — `mv` to another directory renames the page to its slug  **P1**

- **Cause:** `crates/confed-core/src/local.rs:27` `move_page`:
  `title_changed = rename_title || name != record.title` compares the destination *filename*
  with the *title*.
- **Fix:** compare the new filename with the old filename; change the title only with
  `--rename-title` or when the filename itself changed.
- **Test:** move `Q- what -x-.md` (title `Q: what *x*?`) to another dir → title kept.

### TREE-4 / TREE-5 — moving to the top, or `--position` at the top, can put a page inside a folder  **P1**

- **Cause:** `crates/confed-core/src/sync/push.rs:1338` `move_to_top` and
  `crates/confed-cli/src/commands/mv.rs:138` `reorder_target` treat pages under
  folders/whiteboards/databases (recorded with `parent_id = NULL`) as top-level siblings and
  move the page next to one of them — i.e. into the container.
- **Fix:** candidates exclude pages with a container parent; on Cloud, moving to the top uses
  the server's real top level (v1 `move/append` to the space root is not available — use the
  home page's sibling list from `api/v2/spaces/{id}/pages?depth=root`).
- **Tests:** scenarios with a page under a folder sorting last / at position 0.

### TREE-12 — `mv <page> <dir>/` renames the page to the directory's name  **P3**

- **Fix:** a trailing `/` (or an existing directory) means "into it, same name", like `mv(1)`.

### SYNC-7 — a file moved by hand: human status says "in sync"; pull moves it back; sidecars left behind  **P3**

- **Fix:** human `status` shows `moved_from`; a hand move into another page's folder is
  treated as a parent change (push moves the page) or explicitly reported and undone; old
  sidecars are moved/removed with the file (also after `rm` + `push --allow-delete`).

### SYNC-6 — docs disagree on what a server rename does to the file  **P3**

- `docs/format.md` says the file is not renamed; `docs/sync.md` says it is (the code renames).
  After WP3, decide and make both say the same.

---

## WP10 — Connecting and credentials

### L7 — a wrong or revoked Cloud token is not reported as an auth failure  **P1, mock**

- **Symptom:** `whoami` → exit 7 "the credential works, but lacks the permission"; `fetch`,
  `pull`, `tree --remote` → exit 6 "not found: GET api/v2/spaces/{id}/pages"; `log` → exit 7.
  Only `init` says exit 3. `docs/commands.md` (`whoami`: "exit 3 means the token is wrong or
  expired") and the exit-code table promise 3.
- **Cause:** Cloud answers bad Basic auth with 403 (v1, body "Request rejected because caller
  cannot access Confluence" / "Current user not permitted to use Confluence") and 404 (v2).
- **Fix:** in `crates/confed-api/src/error.rs` (~77) map those 403 bodies to `Auth`; on a 404
  for the space listing (or any first request of a command), re-check `rest/api/user/current`
  once and report `Auth` if that is refused. `whoami` itself must exit 3.
- **Mock/wiremock:** a bad token gets 403 with that body on v1 and 404 on v2.

### L8 — an `http://` base URL fails as "no permission"  **P2**

- The redirect to https drops the `Authorization` header. **Fix:** refuse `http://` for
  `*.atlassian.net` (or upgrade to https with a warning).

### L9 — a base URL without `/wiki`, or a non-existent site, dumps an HTML page  **P3**

- **Fix:** detect an HTML 404 from `*.atlassian.net` and say "add `/wiki`" or "no Confluence at
  this address"; never put raw HTML in a message (truncate to the `<title>`).

### L10 — `clone '~<account-id>'` makes a directory named `~<account-id>`  **P3**

- A shell reads a leading `~` as a home directory. **Fix:** default to `@<username>` as
  `instance` does (`docs/commands.md` "confed instance").

### L3 — `push -m` is not recorded on a page create  **P3**

- `NewPage` (`crates/confed-api/src/types.rs:252`) has no message; Cloud `create_page`
  (`crates/confed-cloud/src/lib.rs` ~315) never sends one. **Fix:** add it; send
  `version.message` on create (Cloud v2 accepts it; check DC too).

### L4 — Cloud `author` and `confed log` show the account id  **P3**

- **Fix:** resolve the author's display name through the users cache (as mentions are) and
  show it; keep the id in JSON as `author_id`.

### L6 — `.state.db` and `.pages.db` are created 0644  **P3**

- They hold page bodies. **Fix:** create them 0600 (as `.session.db`); `doctor` warns.

### L5 — the "retrying" log line says `delay_ms=0` for a 429  **P3**

- The pause lives in the pacer (`crates/confed-api/src/http.rs:513`), so the log misleads.
  **Fix:** log the pacer's wait.

---

## WP11 — Instance and admin

### INST-8 — `instance mv --push-first` fails for pages without children  **P1**

- **Cause:** `crates/confed-cli/src/commands/instance/mv.rs` ~251 always adds
  `<children_dir>/**` to the push scope; a scope entry matching nothing is exit 6.
- **Fix:** add the glob only when the directory exists (or push with a lenient scope).
- **Test:** `crates/confed/tests/instance.rs`: leaf page with a local edit, `--push-first`.

### INST-9 — a cross-space move left a link broken and still exited 0  **P1, intermittent**

- Seen once in 7 identical moves: after the move, a moved page's link to a page left behind
  read `ri:space-key="<destination>"` — a page that does not exist there. confed knew the
  target, listed it in `links_broken`, warned, and exited 0 with `verified` true.
- **Fix:** in `crates/confed-core/src/crossmove.rs` `fix_links` (~2017–2110), a link that
  resolved before the move and does not after it, whose target confed knows, is repaired even
  when the server touched the page (`links_by_server`); if it cannot be repaired the move exits
  8 with a hint, and `verified` includes link checks.
- **Test:** `cross_space.rs` with a mock that rewrites the link to the wrong space on move.

### INST-7 — `instance add KEY DIR` silently re-points a registered space  **P2**

- **Fix:** refuse (exit 7) when the key is registered to another directory, unless `--force`.

### INST-1 — an unknown Cloud account id is exit 1 with a raw 400  **P2**

- `group add`, `perms grant user:…`: Cloud answers 400 "User not found in Confluence
  database" / "No user found with accountId(s)". `change_members`
  (`crates/confed-cli/src/commands/admin.rs:398`) maps only `NotFound`.
- **Fix:** look the user up first (as `group remove` does) or map those 400s to
  `unknown_user`, exit 6, listed in `unknown_users`.

### INST-2 — group add/remove report a stale `members` on Cloud  **P2**

- Cloud's membership listing lags a change by 1–3 s.
- **Fix:** compute `users`/`already_members` from the write results, and read `members` back
  with a short poll until it reflects the change (bounded, e.g. 5 s), or report the expected
  set and say it was not confirmed.

### INST-3 — `--dry-run` says yes to writes Cloud refuses  **P2**

- `admin user create/update/disable/delete --dry-run` and a role grant to `anonymous` exit 0;
  the real run exits 9. **Fix:** the dry run runs the same flavor/mode checks and exits 9.
  Also fix the glued message "… not through Confluence is not available on Confluence cloud".

### INST-5 — small inconsistencies  **P3**

- Interrupted `instance mv --json` prints no envelope.
- `instance status`/`pull` drop the "unfinished move" warning.
- `instance resume -q` is not quiet.
- `instance mv SRC --before X` without DEST is exit 2 though `confed mv` allows it.
- `perms grant --role Nope` exit 2 (docs: 6); `perms grant group:missing` exit 6 without
  `kind`; `user groups <unknown>` raw text without `kind`.
- `perms revoke --role` for a subject with no role reports a revoke; role grants have no
  `held` read-back.
- `instance create --permissions-from --dry-run` names roles by id, not name.
- Messages "Discarded mv-… is at `done`", "discarding the unfinished move mv-… is at `planned`".
- `instance doctor` during an unfinished move contradicts its own journal check.
- `instance clone --exclude a,b` ignores the comma list silently (accept commas, warn on
  unknown keys).
- In a workspace using the root's credential, `doctor` says the token is in `.session.db` and
  `config --list` shows `username`/`token` unset.
- `doctor --fix` of a rules copy reports the pre-fix detail.
- `search 'a AND b'` (not CQL) → raw 400, exit 1; should be exit 2 with a quoting hint.
- `export nope.md` → "Nothing matched." exit 0 (pull/push/diff exit 6).

---

## WP12 — Smaller sync issues

- **SYNC-9 (P3):** a hand-edited `page_id` reads as "Deleted locally" (so
  `push --allow-delete` would delete the real page). Report it as tampering
  (`docs/format.md` promises that).
- **SYNC-10 (P3):** after `.state.db` is rebuilt, every page is listed twice (`?` and `R`),
  and human status lists existing files as "New on the server". Match files to remote pages by
  `page_id` in status as pull already does (`adopted`).
- **SYNC-11 (P3):** `confed new` does not take the workspace lock. Take it.

---

## WP13 — Mock, docs and bookkeeping

- [ ] `MockClient` (Cloud mode) models every item of "What Cloud does that the mock does not"
  that a fix above relies on, each with a unit test in `mock.rs`.
- [ ] `docs/adrs/ADR-0017-inline-comment-marks.md` §11: record Q1 (yes, with the CM-4/CM-9
  caveat) and Q2 (no version bump on Cloud); `docs/plans/PLAN-0010-inline-marks.md` milestone item
  checked.
- [ ] `docs/adrs/ADR-0003-storage-format-on-cloud.md`: record that storage works on Cloud for
  confed-written content (the 30-fixture corpus round-trips under Cloud's normalisation, and
  no-op pushes create no version) and list the editor-authored elements that needed work
  (WP4).
- [ ] `docs/format.md` lossiness table: add a "verified on Cloud 2026-12-01" note and the
  Cloud-only rows (numbered rows, inline cards, emoji, layouts, task ids).
- [ ] `crates/confed-cloud/README.md`: table of the v1 routes still used on Cloud with their
  deprecation status (item 11 above), dated; #85's v1 item can then be checked off.
- [ ] `docs/troubleshooting.md`: 403 "cannot access Confluence", 415 on attachment update
  (old versions), 400 "Can not create inline comment".

## Milestone check

- [ ] Every finding above has an offline test that fails on 0.24.4 and passes after the fix.
- [ ] A live re-run of the repro steps in this file (by hand or through the #110 harness)
  reproduces none of them; the result is recorded on #119.
- [ ] `make ci` green; released per `AGENTS.md`.
