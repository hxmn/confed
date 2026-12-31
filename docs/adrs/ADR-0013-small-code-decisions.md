# ADR-0013: Small code decisions

Status: accepted.

Each entry is one small technical decision and why it matters. The code carries the bold
line and a link here, as in `ADR-0013#d7`. Append new entries at the end and never
renumber: the code refers to the numbers. A decision that needs more than a few lines gets
an ADR of its own. How a Confluence server behaves belongs in
[SPEC-0001](../specs/SPEC-0001-confluence-server-behaviour.md).

## confed-api

### D1

**A gateway that still fails after retries is a network error.**
(`confed-api/src/error.rs`)

A gateway that still cannot reach Confluence after the retries: the network, from where
confed stands, not a server answer.

### D2

**A message never repeats its source; `with_causes` prints the whole chain.**
(`confed-api/src/error.rs`)

reqwest's own message is only the outermost layer ("error sending request for url …"); why
— a refused certificate, a reset, a name that does not resolve — is further down the
chain. So every place that shows or stores an error as text uses `with_causes`, not
`to_string`. It leaves out a cause whose text is already there.

### D3

**A web page is named by its title, never quoted whole.** (`confed-api/src/error.rs`)

A web page — a site's own 404, a login page, a proxy's error — is never put in a message
whole: its title says what it is. Often it means the address is not Confluence's (on
Cloud, the `/wiki` left off).

### D4

**ring stays until the move to aws-lc-rs is made on its own.** (`confed-api/src/http.rs`)

rustls 0.23.48 deprecates its ring provider, which has no post-quantum key exchange. ring
stays until the move to aws-lc-rs, a backend that changes the release builds and the
licences shipped, is made as a change of its own.

### D5

**The header strings are wiped once reqwest has its copy.** (`confed-api/src/http.rs`)

The header is built in strings that are wiped once reqwest has its copy, which it marks
sensitive and keeps out of its logs.

### D6

**Full jitter without a rand dependency.** (`confed-api/src/http.rs`)

Full jitter: uniform in [0, capped]. Cheap xorshift, no rand dependency.

### D7

**Recover slowly after a 429.** (`confed-api/src/http.rs`)

Recover slowly: 10% back toward the floor per successful call.

### D8

**No client-wide deadline: it would cut off large attachments.**
(`confed-api/src/http.rs`)

No client-wide deadline: it would cover a whole attachment transfer, and a large file on a
slow line would always run out of it. Each request is bounded by what it waits for instead
— see [`Wait`].

### D9

**An id holding `..` would reach another endpoint with the credential.**
(`confed-api/src/http.rs`)

Ids go into paths as they are; one that is `..`, or holds it, would name another endpoint
of the same server, with the credential.

### D10

**`Url::join` also accepts `\` and drops tabs, so such paths are refused.**
(`confed-api/src/http.rs`)

`Url::join` also takes `\` for a separator and drops tabs and line breaks, so `1001\..\..`
or `.\t.` would climb all the same: such a path is refused outright.

### D11

**A MutexGuard held across an await would make the future !Send.**
(`confed-api/src/http.rs`)

Bind first: an `if let` keeps its scrutinee's temporaries alive for the whole block, and a
`MutexGuard` held across an await makes the returned future `!Send` — which
`ConfluenceClient` requires.

### D12

**After a gateway error only a request safe to repeat is sent again.**
(`confed-api/src/http.rs`)

A 429 is a refusal: nothing was done, so anything may be sent again. A gateway's 502–504
says nothing of the sort — the gateway may have given up while Confluence went on to do
the work — so only a request safe to repeat is.

### D13

**A retried DELETE that finds nothing has succeeded.** (`confed-api/src/http.rs`)

A DELETE sent again after a gateway gave up on the first may find what it deletes already
gone: the first did reach Confluence. That is the delete done, not a 404.

### D14

**A non-idempotent request is retried only if it never reached the server.**
(`confed-api/src/http.rs`)

Retrying a non-idempotent request is only safe when the request never reached the server.

### D15

**A body carrying a password is wiped once sent.** (`confed-api/src/http.rs`)

A body carrying a password is wiped once sent; this copy at least.

### D16

**Bodies are safe to trace, except those carrying a password.** (`confed-api/src/http.rs`)

Credentials travel in headers, so a body is safe to show when tracing what was sent —
except the few that carry a password themselves.

### D17

**Synced before the rename, so a crash cannot leave an empty file.**
(`confed-api/src/http.rs`, `confed-core/src/sync/files.rs`)

On disk before it takes the attachment's name, so a crash cannot leave a file of that name
with nothing in it.

Written and synced before it takes the file's place: a crash after the rename must find
the new content, not an empty file the rename made visible before its data reached the
disk.

### D18

**A partial download left behind would be offered to the next push.**
(`confed-api/src/http.rs`)

A half-written download is confed's mess to clean up: leaving it in a page's sidecar
directory would offer it to the next push as content.

### D19

**Streamed: an attachment can be larger than memory.** (`confed-api/src/http.rs`)

Streamed from disk, never read into memory whole: an attachment can be larger than the
memory confed may use.

### D20

**A web page here is almost always a sign-on proxy's login page.**
(`confed-api/src/http.rs`)

A web page where the API was asked: almost always a single sign-on proxy's sign-in page,
which a JSON parse error would only hide.

### D21

**Not under the state lock, which callers may hold.** (`confed-api/src/mock.rs`)

Not under the state lock: callers may hold it.

### D22

**The credential never follows a next link to another host.**
(`confed-api/src/paginate.rs`)

A next link on another host — a proxy's own name, a misconfigured base URL — is followed
on this one: the request carries the credential, and only the path and cursor are the
server's to say.

### D23

**A repeated page would loop, and leaves the list incomplete.**
(`confed-api/src/paginate.rs`)

The same page again would loop for ever; a list read that far is not complete, and must
not be taken for it.

### D24

**A server that ignores the `type` clause is not believed.** (`confed-api/src/wire/v1.rs`)

A server that ignores the `type` clause must not have its pages mistaken for what was
asked about.

## confed-cli

### D25

**`directory` is already the id of -C.** (`confed-cli/src/cli.rs`)

Its own id: `directory` is already -C's, and clap would let one overwrite the other.

### D26

**`--version N` is the page's version here, not confed's.** (`confed-cli/src/cli.rs`)

`--version N` is this command's own: the version of the page, not confed's.

### D27

**Copying a file onto itself would empty it.** (`confed-cli/src/commands/attach.rs`)

A file already in the sidecar is attached as it is. Copying a file onto itself opens it
for writing first, which empties it.

### D28

**A path here could remove a file outside the sidecar.**
(`confed-cli/src/commands/attach.rs`)

A file name, never a path: `../../notes.txt` or an absolute path would remove a file
outside the sidecar.

### D29

**Deleting an attachment must never license deleting its page.**
(`confed-cli/src/commands/attach.rs`)

`allow_attachment_delete`, not `allow_delete`: removing an attachment must not become a
way to delete the page it hangs off. This file, and nothing else: not the page's other
staged deletions, nor its unpushed edits.

### D30

**`result` is the old key, kept for scripts.** (`confed-cli/src/commands/comment.rs`)

`push`, as `add --push` names it; `result` is the old name, kept for scripts that read it.

### D31

**A reply is as resolved as its thread.** (`confed-cli/src/commands/comment.rs`)

A reply has no status of its own: it is as resolved as its thread.

### D32

**Checked against the base, so a bad anchor fails before any write.**
(`confed-cli/src/commands/comment.rs`)

An inline anchor must name one place in the page's text, as Confluence extracts it.
Checked against the base copy, so a missing or ambiguous anchor fails before anything is
written or sent.

### D33

**Another server is another instance: its pages are not these pages.**
(`confed-cli/src/commands/config.rs`)

Another server than the one this workspace's session is for is a different instance: its
pages are not this workspace's pages.

### D34

**Any other context would report changes the user never made.**
(`confed-cli/src/commands/diff.rs`)

The same context the file on disk was rendered with. Anything less — no resolved people,
no page links — re-renders the base differently and reports changes the user never made.

### D35

**Rendering the base again can differ without anyone's edit.**
(`confed-cli/src/commands/diff.rs`)

The file is what pull wrote: `status` calls it unchanged, and so does diff. Rendering the
base again can come out differently — a table padded otherwise — and that is not a change
anyone made.

### D36

**Opening the store would create it in somebody else's workspace.**
(`confed-cli/src/commands/init.rs`)

Opening the store would create it, in somebody else's workspace.

### D37

**A keyring read can raise a dialog nobody is there to answer.**
(`confed-cli/src/commands/init.rs`)

A keyring read can raise a password dialog nobody is there to answer.

### D38

**A borrowed token goes only where it came from.** (`confed-cli/src/commands/init.rs`)

The borrowed token must not be sent anywhere but where it came from.

### D39

**A directory is never silently bound to a different space.**
(`confed-cli/src/commands/init.rs`)

Refuse to silently re-bind a directory to a different space.

### D40

**Verified first: a bad token must leave no state behind.**
(`confed-cli/src/commands/init.rs`)

Verify before storing anything: a bad token should not leave state behind.

### D41

**A dry run must not write, and `--push-first` does.**
(`confed-cli/src/commands/instance/mv.rs`)

`--push-first` writes to the server before the plan is made, which a dry run promises not
to do.

### D42

**Sharing must not sign a workspace in as somebody else.**
(`confed-cli/src/commands/instance/setup.rs`)

`whoami` vouches for one credential. Every workspace whose own is removed must have held
the same account on the same server, or sharing would quietly sign it in as somebody else.

### D43

**The shared secret may be the very same keyring entry.**
(`confed-cli/src/commands/instance/setup.rs`)

The shared one may be the very same keyring entry.

### D44

**The copy already registered may be the one that holds the work.**
(`confed-cli/src/commands/instance/setup.rs`)

A space already registered elsewhere is not quietly pointed at another directory: the one
it has may be the copy that holds the work.

### D45

**Unpushed files are local work that no page state shows.**
(`confed-cli/src/commands/instance/setup.rs`)

Files attached, changed or removed and not pushed are local work too, which no page's
state shows.

### D46

**An unfinished move still needs its workspace.**
(`confed-cli/src/commands/instance/setup.rs`)

A move between spaces that is not finished still needs the workspace to finish, or to
undo.

### D47

**Only a member directory strictly inside the root is ever removed.**
(`confed-cli/src/commands/instance/setup.rs`)

Never anything but a member directory strictly inside the root.

### D48

**A page with an unknown parent is shown at the top, not dropped.**
(`confed-cli/src/commands/mkdocs.rs`)

A page whose parent is not in the workspace is shown at the top level, rather than
vanishing from the navigation.

### D49

**A hierarchy cycle must not drop pages from the site.**
(`confed-cli/src/commands/mkdocs.rs`)

A cycle in the hierarchy leaves pages with no root to hang from. Showing them at the top
level is better than dropping them from the site.

### D50

**A hierarchy cycle would recurse forever.** (`confed-cli/src/commands/mkdocs.rs`)

A cycle in the hierarchy would otherwise recurse forever.

### D51

**Only a `docs/` of symlinks is rebuilt; anything else is the user's.**
(`confed-cli/src/commands/mkdocs.rs`)

Rebuilt from scratch, so pages deleted since last time do not linger — but only a `docs/`
of symlinks, which is what this command makes. One that holds anything else is a page
folder (a top-level page titled "docs") or the user's own, and removing it would lose
their files.

### D52

**A missing `confed:` block marks the page as new.** (`confed-cli/src/commands/new.rs`)

No `confed:` block: that is what marks the page as new.

### D53

**A restore is a local change on top of the current base.**
(`confed-cli/src/commands/restore.rs`)

The text and the title of that version; the managed block stays the file's, so the restore
is a change on top of what it is based on.

### D54

**Every page is checked before any is removed.** (`confed-cli/src/commands/rm.rs`)

Every name resolved and every page checked before anything is removed: one that cannot go
stops the lot.

### D55

**A server delete cannot be undone, so it is confirmed first.**
(`confed-cli/src/commands/rm.rs`)

Deleting on the server is not undoable from confed's side: asked before anything is
removed, here or there. Unattended, only `--yes` says yes — as for every destructive
command.

### D56

**An unscoped push would upload and delete unrelated pages.**
(`confed-cli/src/commands/rm.rs`)

Only the pages named: an unscoped push would also upload every other edit and delete any
other page whose file is missing.

### D57

**`and`/`or` between plain words is text, not CQL.** (`confed-cli/src/commands/search.rs`)

An operator makes it CQL; `and`/`or` between plain words do not — "a AND b" is words to
look for, not a query (CQL wants a field on each side).

### D58

**An empty scope means every page, so a filter with no hits stops here.**
(`confed-cli/src/commands/sync_cmds.rs`)

An empty scope means every page, so a filter that matched nothing must stop here: `--label
typo --reset` would otherwise discard the local edits of the whole space.

### D59

**A child of an unlisted parent is shown at the top.** (`confed-cli/src/commands/tree.rs`)

A parent the listing does not have (a restricted page) puts its children at the top, where
they can still be seen.

### D60

**The probe is a write request, so it runs only when asked.**
(`confed-cli/src/commands/whoami.rs`)

Only when asked: it is a move request against a real page, under a target that cannot
exist, so nothing moves — but it is a write request.

### D61

**A stored secret goes only to the origin it was stored for.**
(`confed-cli/src/context.rs`)

A stored secret goes only to the origin it was stored for. A base URL from the flag, the
environment or the config that points elsewhere — a staging URL left in the shell — would
otherwise get this workspace's credential, and its pages taken for this space's.

### D62

**A climb above the workspace is kept for the caller to refuse.**
(`confed-cli/src/context.rs`)

Climbing above the workspace is kept, for the caller to refuse — not quietly taken back to
its root.

### D63

**The TUI owns its runtime: its event loop is synchronous.** (`confed-cli/src/lib.rs`)

The TUI owns its own runtime: its event loop is synchronous and hands work to tokio,
rather than being driven by it.

### D64

**The OS keyring blocks, so credentials are read outside the runtime.**
(`confed-cli/src/lib.rs`)

Credentials are read here, outside the runtime: the OS keyring blocks.

### D65

**Only a command that will use a credential reads one.** (`confed-cli/src/lib.rs`)

A credential is read only by a command that will use one. Any other loads it itself,
should it turn out to need the server.

### D66

**A terminal that would echo the secret is refused.** (`confed-cli/src/prompt.rs`)

A terminal that will not stop echoing would show the secret to anyone looking, and leave
it in the scrollback: refuse rather than read it.

## confed-cloud

### D67

**A refused label must not hide the id of the page just created.**
(`confed-cloud/src/lib.rs`, `confed-dc/src/lib.rs`)

The page exists from here on: a label the server refuses must not turn its creation into
an error, or the caller would never learn the page's id and create it again. The page
comes back with the labels it has, and the next push adds the rest.

### D68

**A parent that is not a page is never pushed back.** (`confed-cloud/src/v2.rs`)

Under something that is not a page, the page is top-level as far as confed can tell: its
parent is never listed, and a push must not try to put it back under that id.

## confed-converter

### D69

**A comment mark must not make its block look edited.**
(`confed-converter/src/blockmap.rs`)

Inline comment marks are a layer over the content, never content: a block whose only
difference is a mark must hash the same, or an untouched paragraph would be regenerated
because somebody commented on it.

### D70

**Column padding is layout and must not make a table look edited.**
(`confed-converter/src/blockmap.rs`)

A table's column padding is layout, not content: one cell that renders wider re-pads every
row, and that must not make the table — or, through a stale block map, the whole page —
look changed.

### D71

**Cosmetic trailing whitespace must not regenerate a block.**
(`confed-converter/src/blockmap.rs`)

Normalize trailing whitespace so cosmetic edits do not look like content changes and force
a needless block regeneration.

### D72

**Fixed seed: reproducible failures beat a wider search.**
(`confed-converter/src/corpus_tests/patching.rs`)

A deterministic LCG: reproducible failures beat a wider search.

### D73

**Removing a block can fuse its neighbouring lists.**
(`confed-converter/src/corpus_tests/patching.rs`)

Removing a block can make its neighbours *adjacent*, and two adjacent Markdown lists with
the same bullet are one list — the text genuinely says something different now, so those
neighbours count as edited. This is the one documented case where deleting a block
regenerates more than itself (see README, "Fusion").

### D74

**A stray close tag stays as text so spans still cover the document.**
(`confed-converter/src/dom.rs`)

A close tag with nothing open: keep the bytes as text so spans still reconstruct the
document.

### D75

**A stack: this check is what makes recursion safe elsewhere.**
(`confed-converter/src/dom.rs`)

A stack, not recursion: this is the check that keeps recursion safe.

### D76

**The scan is capped so a lone `&` stays cheap.** (`confed-converter/src/dom.rs`)

Longest entity name is `NegativeVeryThinSpace`; cap the scan so a lone `&` in prose does
not cost a linear search of the rest of the document. Scanning bytes (not chars) is safe
because an entity name is ASCII — a multi-byte character just ends the scan.

### D77

**The reader knows no void elements and would refuse a bare `<br>`.**
(`confed-converter/src/dom.rs`)

The names are matched here rather than by the reader, which knows nothing of void
elements: a bare `<br>` would leave it waiting for a `</br>` and refuse the `</p>` that
really closes the paragraph — the same input [`parse_fragment`] reads without complaint.

### D78

**Browsers read `</br>` as a break.** (`confed-converter/src/dom.rs`)

`</br>` closes nothing: browsers read it as another break.

### D79

**Every public item is a semver commitment, so the rest is private.**
(`confed-converter/src/lib.rs`)

What confed-core needs and nothing else is public: each public item is a semver commitment
once the crate is on crates.io. The modules below the three public ones are how conversion
works, not what it offers.

### D80

**A note panel reads as IMPORTANT so an edit keeps the panel.**
(`confed-converter/src/macros.rs`)

The alert that writes back as `note`, so an edit keeps the panel.

### D81

**A panel is a box, not a severity.** (`confed-converter/src/macros.rs`)

A panel is a box, not a severity.

### D82

**Code parameters Markdown cannot spell preserve the whole block.**
(`confed-converter/src/macros.rs`)

A code fence carries a language and nothing else. `collapse`, `linenumbers`, `theme`… have
no Markdown spelling, so a macro that sets one goes to a preserved block rather than
losing it.

### D83

**An unknown emoticon would vanish, so its block is preserved.**
(`confed-converter/src/macros.rs`)

An emoticon we have no character for would silently vanish.

### D84

**A stray processing instruction preserves the block verbatim.**
(`confed-converter/src/macros.rs`)

A stray processing instruction or doctype inside a block is odd enough that preserving the
block verbatim is the safe answer.

### D85

**The latest opener wins, since numeric ids may repeat.**
(`confed-converter/src/marks.rs`)

Openers awaiting their closer. Numeric ids may repeat (a comment split across blocks), so
the latest opener wins; `new` nests by a stack.

### D86

**A break at a span's edge would step the mark into the next block.**
(`confed-converter/src/marks.rs`)

Line breaks at a span's edges belong to no span. Left in, an edge after a blank line would
be read as the next block's first line and stepped into it — into a fence's opening
backticks, say.

### D87

**Spans nest: longest opens first, latest opened closes first.**
(`confed-converter/src/marks.rs`)

Spans nest: at one offset the longest span opens first, and a span that opened later
closes first.

### D88

**Inserted characters belong with what follows them.** (`confed-converter/src/marks.rs`)

Characters `to` has that `from` does not (an escaping backslash, emphasis delimiters)
belong with what follows them: a sentinel at that boundary goes before the insertion, not
after.

### D89

**Every macro but `status` is block-level.** (`confed-converter/src/pretty.rs`)

A macro is block-level unless it renders inline; `status` is the one Confluence puts in
the middle of a sentence.

### D90

**Mixed content keeps its bytes.** (`confed-converter/src/pretty.rs`)

Anything else — inline markup, text, CDATA, a container holding a mix of the two — keeps
the bytes it came with.

### D91

**A level the printer may not touch is copied whole.** (`confed-converter/src/pretty.rs`)

Not a level the printer may touch, so neither may this: copy it whole, gaps between
siblings included.

### D92

**Unescaping would read `&nbsp;` as a plain space.** (`confed-converter/src/pretty.rs`)

The raw text, not its unescaped form: unescaping reads `&nbsp;` as a plain space.

### D93

**Whitespace between blocks is the patcher's gap, never lost.**
(`confed-converter/src/storage_parse.rs`)

Whitespace between blocks belongs to no block. It is recovered by the patcher as the gap
between consecutive spans, so it is never lost.

### D94

**Nothing recursive may enter a block nested too deep.**
(`confed-converter/src/storage_parse.rs`)

Nothing that recurses may look inside a block nested too deep to parse.

### D95

**A block that renders to nothing becomes gap, re-emitted verbatim.**
(`confed-converter/src/to_markdown.rs`)

Render first, assemble second: a block that renders to nothing is dropped from the map
entirely and its bytes become part of the inter-block gap, which the patcher re-emits
verbatim. That keeps the `<p></p>` spacer paragraphs Confluence emits constantly out of
the Markdown without ever losing them.

### D96

**An unresolved mention would link to the wrong profile.**
(`confed-converter/src/to_markdown.rs`)

A mention confed could not resolve would render as a link to the wrong profile. Keeping
the block verbatim is both honest and lossless, and it heals itself on the next pull that
can resolve the person.

### D97

**Lists either side of a dropped block must not fuse.**
(`confed-converter/src/to_markdown.rs`)

Dropped into the gap, so the blocks either side of it meet in the Markdown: a list after
it must still differ from the list before it, or the two fuse.

### D98

**Marks come from a second render so the block hashes as without them.**
(`confed-converter/src/to_markdown.rs`)

Inline comment marks are placed by a second render that drops a sentinel wherever a marker
opens or closes, mapped back onto the canonical text so the block reads — and hashes —
exactly as it would without them.

### D99

**Neighbouring ordered lists alternate delimiters so they do not fuse.**
(`confed-converter/src/to_markdown.rs`)

Ordered lists alternate their delimiter instead: `1.` after `1)`, `1)` after `1.`.
Remembered as the delimiter itself, so a third list does not repeat the second's and fuse
with it.

### D100

**CommonMark would drop a trailing ` #` from a heading.**
(`confed-converter/src/to_markdown.rs`)

A trailing ` #` is a heading's optional closing sequence to CommonMark, and would vanish
on the way back: the last `#` is escaped so it stays text.

### D101

**A ```confluence fence goes up as markup, so a sample keeps its macro.**
(`confed-converter/src/to_markdown.rs`)

A ```confluence fence is a preserved block, whose text goes up as markup: a code sample in
that language is kept whole, so its fence holds the macro and not the sample.

### D102

**A bold first paragraph is body text, never the title.**
(`confed-converter/src/to_markdown.rs`)

The title on the alert line, `> [!NOTE] Title`: a bold first paragraph is body text, never
taken for the title.

### D103

**Blocks packed tight would fuse on the way back.**
(`confed-converter/src/to_markdown.rs`)

Written the GitHub way, its blocks apart: paragraphs packed tight would fuse on the way
back. A `<details>` is one block whatever blank lines it holds (see `mdblock::groups`).

### D104

**No Markdown carries a lozenge, so its block is preserved.**
(`confed-converter/src/to_markdown.rs`)

No Markdown spelling carries a lozenge and its colour back, so its block is kept as it is:
an edit beside it — another cell of the same table — must not turn it into bold text.

### D105

**Escaped now, or the next pull would read as an edit.**
(`confed-converter/src/to_markdown.rs`)

The brackets are escaped so this is already the form a re-render produces: `**[X]**` would
come back as `**\[X\]**` on the next pull and read as a spurious edit.

### D106

**A node too deep to read falls back to verbatim.**
(`confed-converter/src/to_markdown.rs`)

`classify` preserves any block holding one, so this is never reached; should it be, the
block falls back to verbatim rather than dropping what it could not read.

### D107

**Inline HTML survives the round trip where CommonMark has no spelling.**
(`confed-converter/src/to_markdown.rs`)

No CommonMark spelling; inline HTML is the honest representation and survives a round trip
untouched.

### D108

**A mark cannot sit in a code span, so it wraps the span.**
(`confed-converter/src/to_markdown.rs`)

A mark cannot sit inside a code span, so a marker in here wraps the whole span instead.

### D109

**Adjacent backtick runs would join, so this one is HTML.**
(`confed-converter/src/to_markdown.rs`)

Right after another code span, backticks would join the two into one run: written as HTML
there instead.

### D110

**No Markdown goes back as a date element, so the block is preserved.**
(`confed-converter/src/to_markdown.rs`)

Shown as its date, but no Markdown spelling goes back as a date element — the due date of
a task — so the block is kept as it is.

### D111

**Unmapped inline styling is accepted lossiness.** (`confed-converter/src/to_markdown.rs`)

span, ac:inline-comment-marker, ac:link-body, anything else we recognised: render the
children and drop the wrapper. This is the "unmapped inline styling is accepted lossiness"
of design 03 §3.

### D112

**Emphasis delimiters cannot hug whitespace.** (`confed-converter/src/to_markdown.rs`)

Emphasis delimiters cannot hug whitespace, so push it outside.

### D113

**CommonMark refuses a delimiter run between punctuation and a letter.**
(`confed-converter/src/to_markdown.rs`)

CommonMark refuses a delimiter run with punctuation inside and a letter outside —
`**Note:**text`, `**注意：**请` — and the asterisks come back as text. With punctuation on an
inner edge, the element is written as inline HTML, which passes through whatever is around
it.

### D114

**Adjacent delimiter runs of one character fuse.** (`confed-converter/src/to_markdown.rs`)

And a delimiter written right after another of the same character fuses with it into one
run: `**a***b*` still reads as two, but `**a***(bar)*` does not — a run between a letter
and punctuation only closes. Such emphasis is written as HTML too.

### D115

**A link with no file or title would come back pointing at the space.**
(`confed-converter/src/to_markdown.rs`)

A link by id alone to a page confed has no file or title for has nowhere to point:
rendered, it would lead to the space, and go back up as that.

### D116

**Encoded, so the anchor goes back as its own name.**
(`confed-converter/src/to_markdown.rs`)

Spaces are encoded rather than turned into `-`, so the anchor goes back as the name it is,
not as one with hyphens.

### D117

**A link naming another space must not become this space's file.**
(`confed-converter/src/to_markdown.rs`)

A title alone means this space's page. A link that names another space is that space's
page, even when this one has a page of that title: the file link would hide a link that
leads elsewhere — or nowhere.

### D118

**A bare last tilde could pair with a real `~~`.** (`confed-converter/src/to_markdown.rs`)

Every tilde of a run: leaving the last one bare would let it pair with a real `~~` beside
it.

### D119

**The separator row is at least three wide.** (`confed-converter/src/to_markdown.rs`)

Three, because the separator row is at least `---`.

### D120

**CommonMark reads a mark that opens a line as an HTML block.**
(`confed-converter/src/to_storage.rs`)

A user may have written an inline comment mark at the start of a line, where CommonMark
would read it as an HTML block; the same repair the renderer applies keeps it a paragraph.

### D121

**Checked per block, so a failure names its Markdown line.**
(`confed-converter/src/to_storage.rs`)

Checked block by block, so a failure names the Markdown line that caused it rather than a
byte offset into storage nobody has seen.

### D122

**A block nested too deep would overflow the stack.**
(`confed-converter/src/to_storage.rs`)

Generating recurses through the block; one nested past what any page needs would overflow
the stack, so it is refused first.

### D123

**The server refuses XML control characters without naming a line.**
(`confed-converter/src/to_storage.rs`)

XML 1.0 has no place for most control characters: the server would refuse the whole body,
naming no line. Said here, with the line.

### D124

**The marker goes back before the character its mark stepped over.**
(`confed-converter/src/to_storage.rs`)

A mark cannot open a line, so one meant to cover a line's first word is written a
character in (`s<!--c 7-->econd`). Its marker goes where the mark means, before that
character.

### D125

**This check is all that stops a mangled fence corrupting the page.**
(`confed-converter/src/to_storage.rs`)

The lossless path: the user's bytes go up untouched. The only thing standing between a
mangled edit and a corrupted page is this check.

### D126

**Unreachable nodes render their text rather than vanish.**
(`confed-converter/src/to_storage.rs`)

Anything else (footnotes, description lists, math…) is not reachable with our parser
options; render its text rather than dropping it.

### D127

**A stray tag in an item is text, or the round trip would change it.**
(`confed-converter/src/to_storage.rs`)

A lone line CommonMark took for an HTML block (`- </u>`) that is not markup after all goes
up as the item's text, as a paragraph would — not wrapped in a `<p>` the next round trip
would take away.

### D128

**Only the alert line holds a title; a bold paragraph is body.**
(`confed-converter/src/to_storage.rs`)

The title is the alert line's, `> [!NOTE] Title`. A first paragraph that is all bold is
body text: taken for the title, a panel whose body is one bold paragraph would lose its
body.

### D129

**Malformed HTML was never markup, so it is read again as Markdown.**
(`confed-converter/src/to_storage.rs`)

Hand-written HTML: pass it through when it is well-formed. Otherwise it was never markup —
lines that only looked like tags — so it is read again as the Markdown it is, with the `<`
that starts each line escaped so no line of it can start an HTML block again. Its stray
tags become text, and the Markdown on the lines CommonMark swept in with it is not lost.

### D130

**Drafts are posted through the API, never written into storage.**
(`confed-converter/src/to_storage.rs`)

Drafts are created through the API, never written into storage.

### D131

**A sidecar path is an attachment name, `#` included.**
(`confed-converter/src/to_storage.rs`)

A link into this page's sidecar is a link to an attachment, and the rest of its path is a
file name: a `#` in it is part of the name, not a fragment. Left as a plain <a href> it
would be a dead relative link once the page is back in Confluence. Only paths that really
are inside the sidecar count — a bare `Other.md` is a page, not a file.

### D132

**Editors percent-encode paths; both spellings name one file.**
(`confed-converter/src/to_storage.rs`)

Markdown editors percent-encode a path with a space in it (`Team%20Handbook/…`); the
angle-bracket form spells it as it is. Both name the same file.

### D133

**A map from an older confed holds hashes of another kind.**
(`confed-converter/src/to_storage.rs`)

From the base Markdown, which the map was just checked against: a map an older confed
recorded holds hashes of another kind.

### D134

**Bytes before the first block belong to no block and are kept.**
(`confed-converter/src/to_storage.rs`)

Everything before the first block (a stray comment, indentation) is not owned by any
block, so it rides along at the front. With no blocks at all — a page of nothing but
spacer paragraphs — the whole body is unowned, and kept.

### D135

**Closing tags after a deleted block still have to close.**
(`confed-converter/src/to_storage.rs`)

The tags between a deleted block and the next — a layout section ending — still close what
they close.

### D136

**Untouched rows and items keep their bytes.** (`confed-converter/src/to_storage.rs`)

One table, list or task list edited in place: its unchanged rows or items keep their
bytes, and only the edited ones are regenerated — a one-word fix in a cell does not
rewrite the table, and what Markdown cannot spell survives in the rest.

### D137

**Untrimmed: unedited blocks reproduce the base byte for byte.**
(`confed-converter/src/to_storage.rs`)

No trimming: with every block unchanged, `prefix + Σ(span + gap)` is the base document
byte for byte, and that identity is a tested guarantee.

### D138

**Glued emphasis is covered from the storage side.**
(`confed-converter/tests/e2e/scenario_0007_conversion/generated.rs`)

Words apart, as people type them. Glued together, emphasis tokens make delimiter runs
(`**a***b**c***`) that no one writes and CommonMark resolves by rules no renderer can
invert; elements side by side are covered from the storage side, where Confluence does
produce them.

### D139

**A line that is only a break shows nothing.** (`confed-converter/tests/e2e/scenario_0007_conversion/generated.rs`)

A line that is nothing but a break shows nothing, and comes back as nothing: an empty
item, not one holding an invisible break.

### D140

**A break inside a heading is dropped by design.** (`confed-converter/tests/e2e/scenario_0007_conversion/generated.rs`)

A heading is one line, so a break in one is dropped by design.

### D141

**Adjacent runs of one emphasis are merged.** (`confed-converter/tests/e2e/scenario_0007_conversion/generated.rs`)

Two runs of the same emphasis side by side read as one, and are merged.

### D142

**The snapshot shows the shape of the blocks, not offsets.**
(`confed-converter/tests/e2e/scenario_0007_conversion/golden.rs`)

Kind + line range, not byte offsets: the point is the *shape* of the block decomposition,
which is what a reviewer needs to eyeball.

## confed-core

### D143

**Rendered from the root, where the contract files are.**
(`confed-core/src/agent_docs.rs`)

Rendered as the contract files see it, from the workspace root, so the page's links and
images still point at the right files.

### D144

**A page quoting the closing line would end the copy early.**
(`confed-core/src/agent_docs.rs`)

A page quoting the closing line would end the copy early.

### D145

**confed's own files and partial downloads are never attachments.**
(`confed-core/src/attachments.rs`)

confed's own sidecar files are never attachments. Partial downloads are filtered here
rather than in the uploader so that `push --dry-run` does not offer them either.

### D146

**Asked of the disk: the scan leaves out dot-files.** (`confed-core/src/attachments.rs`)

Asked of the disk, not of the scan above: a file the scan leaves out — a dot-file — is
there all the same.

### D147

**Probed last, so it does not hide the plan's other problems.**
(`confed-core/src/crossmove.rs`)

Last, so that a server that cannot move does not hide everything else that is wrong with
the move.

### D148

**A title must be free in both spaces, since the rename comes first.**
(`confed-core/src/crossmove.rs`)

A page that takes a new title is renamed in the source space, before it moves: the title
must be free there too (but for the pages that are leaving), and no two moved pages may
end up with one title.

### D149

**The journal can lag the server, so the server is asked.**
(`confed-core/src/crossmove.rs`)

The journal can lag the server: a process killed between the move and recording it. Ask
where the page is before undoing anything.

### D150

**Aborting now would strand pages still on their way.** (`confed-core/src/crossmove.rs`)

Asked for, and not there yet: the server took the request and may still be at it. Aborting
now would leave the pages to land in the destination with no journal entry left to finish
the move.

### D151

**A rename whose answer was lost is undone too.** (`confed-core/src/crossmove.rs`)

The renames recorded, and any the move asked for whose answer never came back — renamed on
the server all the same. A page that carries its new title is renamed back, whatever the
journal says.

### D152

**A title changed by somebody else is theirs to undo.** (`confed-core/src/crossmove.rs`)

Not recorded, and not carrying the title the move gave it: renamed by somebody else since,
which is theirs, not the move's, to undo.

### D153

**A move is asked for once; a resume waits for it.** (`confed-core/src/crossmove.rs`)

Asked once. A resume of a move the server is still working on waits for it rather than
asking again.

### D154

**Unsaved, a resume would ask for the move again.** (`confed-core/src/crossmove.rs`)

What a resume reads to know the move was asked for. Unsaved, it would ask again; so not
saving it stops the move here.

### D155

**Polled by summary: a subtree's bodies are too much per poll.**
(`confed-core/src/crossmove.rs`)

Polled by summary: where a page is takes no body to say, and a subtree of hundreds would
otherwise be read whole on every poll.

### D156

**A server still moving pages is waited out, never guessed at.**
(`confed-core/src/crossmove.rs`)

The destination must list every moved page: a server still moving them in the background,
or not yet showing them, is waited out by a resume, not guessed at.

### D157

**Nothing is written unless everything can be.** (`confed-core/src/crossmove.rs`)

Every row first, in memory, and where each page's file will go — so that nothing is
written unless all of it can be.

### D158

**The source may think the page deleted; the server says where it is.**
(`confed-core/src/crossmove.rs`)

The source's copy may say the page was deleted: a fetch there after the server moved it
sees it gone. The server says where it is.

### D159

**A file edited since the plan stays a local edit.** (`confed-core/src/crossmove.rs`)

The plan checked every page was in sync, but the file may have been edited since — at the
confirmation prompt, during `--wait`, before a resume. Such an edit is local work: the
page keeps its old base, so it arrives `Modified` rather than adopted as the base and then
re-rendered away by the closing pull.

### D160

**Recorded only once done, or a failed update would never be retried.**
(`confed-core/src/crossmove.rs`)

Done once rewritten, or left to the server. A dead link in the page is no reason to skip
it: recorded before the update, it would keep a page whose update failed from ever being
retried.

### D161

**A link the server broke is pointed back at its page.** (`confed-core/src/crossmove.rs`)

A link the server rewrote during the move to reach nothing, though it reached a page
before: it is pointed back at that page, wherever the move left it. Taken as a move of its
own, from what it names now to where that page is.

### D162

**A link is never called broken on a guess.** (`confed-core/src/crossmove.rs`)

An answer that is not "no" is taken for "yes": a link is not called broken on a guess.

### D163

**The cache keys bodies by version, and the version did not change.**
(`confed-core/src/crossmove.rs`)

The cache keys bodies by version: same version, so it must be told.

### D164

**A link inside CDATA or a comment is not a link.** (`confed-core/src/crossmove/links.rs`)

A CDATA section or comment that opens before it, and is not closed by then, hides it: skip
past its end and look again.

### D165

**A link to nothing is left alone.** (`confed-core/src/crossmove/links.rs`)

Judged by what exists, when that is known: a link to nothing is left as it is — rewriting
it would only move where it fails — and one that reaches its page already needs nothing.

### D166

**A refusal is a permission; `confed init` cannot help.** (`confed-core/src/error.rs`)

Signed in, and refused: a permission, not the credential, so `confed init` is no help (7,
as every `no_permission`).

### D167

**Line endings and edge blank lines are not content.** (`confed-core/src/frontmatter.rs`)

Normalize line endings, the trailing newline and blank lines before the body: none is
content, and `render` writes neither of the last two.

### D168

**A CRLF file must not read as edited.** (`confed-core/src/frontmatter.rs`)

Line endings are not content: a CRLF file (an editor setting, git's `autocrlf`) reads
exactly like its LF copy, so it is neither dirty nor pushed with stray carriage returns.

### D169

**Lines are counted from the top of the file, as an editor does.**
(`confed-core/src/frontmatter.rs`)

A mark's line is reported to a person, who counts from the top of the file, frontmatter
included.

### D170

**A move keeps the title: the file name is only its slug.** (`confed-core/src/local.rs`)

Renaming the file renames the page; moving it under the name it has does not — that name
is the title's slug, which need not be the title.

### D171

**A page apart from its sidecar is worse than a move refused.**
(`confed-core/src/local.rs`)

The page, then its sidecar and children directory. Should one of them fail to follow, what
already moved goes back: a page apart from its attachments and children is worse than a
move refused.

### D172

**A process being spawned briefly holds a copy of the lock.** (`confed-core/src/lock.rs`)

A process another thread is spawning holds a copy of the descriptor until it execs, and
with it the lock this process just let go. That lasts an instant, so a lock that is taken
is tried a few more times before another confed is blamed for it.

### D173

**The pid is a courtesy; the lock is what counts.** (`confed-core/src/lock.rs`)

Who holds it, for the message another run prints. Only a courtesy: the lock is what
counts, not this number.

### D174

**The harness reads output to the end, and `sleep` outlives `flock`.**
(`confed-core/src/lock.rs`)

Detached from the test's output, which the harness reads to the end: the `sleep` outlives
the `flock` killed below.

### D175

**A child holds the descriptor until it execs.** (`confed-core/src/lock.rs`)

flock(1) hands its child the descriptor until the child closes it to exec; killed before
then, the lock lives a moment longer.

### D176

**Page bodies are private to the user.** (`confed-core/src/pagestore.rs`)

Page bodies: the user's alone.

### D177

**A tracked page's file name is reserved before any other.** (`confed-core/src/paths.rs`)

Every tracked page keeps the name it has on disk, and those names are reserved before any
other is given out: a sibling renamed on the server, or a new page, never takes a file
that is there. The one exception is a page renamed on the server whose slug is still the
one confed derived from the title it last synced — its file follows the new title (a name
the user chose for it wins, and only the title changes).

### D178

**A page with an unlisted parent is a sibling of the top pages.**
(`confed-core/src/paths.rs`)

Group siblings so collisions are resolved per directory, not globally. A page whose parent
is not in the listing (a folder, a restricted or trashed page) is placed at the top, so it
is a sibling of the top-level pages there, not of the other children of its unseen parent.

### D179

**A comment never moves to another occurrence of its text.**
(`confed-core/src/reanchor.rs`)

The text was one of several, and some are gone: the one the comment was on may be among
them, and is never swapped for another.

### D180

**Equally plausible places orphan the comment.** (`confed-core/src/reanchor.rs`)

Equally plausible everywhere — refuse to guess.

### D181

**Alignment matters more than density.** (`confed-core/src/reanchor.rs`)

Candidate starts: a coarse sweep, plus every place the anchor's opening words still
appear. Alignment matters more than density — a window that begins a few characters early
carries junk that drags the score below the threshold even when the rest matches well.

### D182

**One pass over the widest window scores every width.** (`confed-core/src/reanchor.rs`)

Every width from one start is a prefix of the widest window, so a single pass over that
window scores them all — at the cost of reading it once, rather than diffing each window
from scratch.

### D183

**A debug build on a busy machine needs a wider budget.** (`confed-core/src/reanchor.rs`)

The regression this guards against took about 500 ms; an unoptimized build on a busy
machine (the rest of the suite running beside it) can take 300, so its budget is wider.

### D184

**Another confed may have moved the page on before the lock.**
(`confed-core/src/resolve.rs`)

What the caller read came before the lock: another confed may have pulled or pushed this
page since. Writing the resolution over that, or the old record back, would undo it — so
both are read again here, and a page that moved on is refused rather than resolved.

### D185

**Adopting the resolved text as base would strand the merge on disk.**
(`confed-core/src/resolve.rs`)

Only the conflicted state changes. `markdown_hash` stays pointing at what the last sync
wrote: the resolved text is a local edit on top of it, so `status` says "modified" and
`push` has something to send. Adopting the resolved hash here would mark the page clean
and silently strand the merge on disk.

### D186

**A token without a user has its own keyring entry.** (`confed-core/src/session.rs`)

Where in the keyring the secret is, when it is not the default for its server and user (a
token with no user: see `account_for_new`).

### D187

**Another confed created it meanwhile, privately too.** (`confed-core/src/session.rs`)

Created meanwhile by another confed: it made it private too.

### D188

**Newlines and tabs are control characters too, but become spaces.**
(`confed-core/src/slug.rs`)

Whitespace is tested first: newlines and tabs are also control characters, and they should
collapse into a space rather than a dash.

### D189

**Leading dots hide a file; trailing dots and spaces break Windows.**
(`confed-core/src/slug.rs`)

A leading dot would hide the file (and collide with the sidecar convention); trailing dots
and spaces are invalid on Windows.

### D190

**Windows reserves device names with any extension.** (`confed-core/src/slug.rs`)

Windows reserves a device name with any extension too: `CON.txt` is the console as much as
`CON` is.

### D191

**The state holds page bodies: private to the user.** (`confed-core/src/state.rs`)

It holds page bodies and comments: the user's alone, as the credential file is.

### D192

**IMMEDIATE makes a second confed wait instead of failing later.**
(`confed-core/src/state.rs`)

IMMEDIATE takes the write lock now, so a second confed waits here (busy_timeout) instead
of failing at the first write.

### D193

**Stored hashes are compared with fresh ones, so their form is fixed.**
(`confed-core/src/state.rs`)

Stored hashes are compared with fresh ones, so their form must never change.

### D194

**A post whose answer was lost is looked for before posting again.**
(`confed-core/src/sync/comment_push.rs`)

A post whose answer was lost may have reached the server: the attempt is journaled first,
and a draft whose attempt is on record is looked for on the page before it is posted again
— as a page create is.

As for sidecar drafts: the attempt is journaled before the post, and a draft whose attempt
is on record is looked for on the page first — its answer may have been lost after the
server took it.

### D195

**Removed at once, so a later failure cannot post it twice.**
(`confed-core/src/sync/comment_push.rs`)

Posted: out of the sidecar now, so a failure later in this push cannot post it twice on
the retry.

### D196

**One failure must not hide what this push already sent.**
(`confed-core/src/sync/comment_push.rs`, `confed-core/src/sync/push.rs`)

One page's failure is reported with the others', not raised: what this push already sent
must still reach the caller.

One file's failure is reported with the pages', not raised: what this push already sent
must still reach the caller.

### D197

**Taking in a new version can move every later draft.**
(`confed-core/src/sync/comment_push.rs`)

Re-read each round: adopting a new page version may re-render the file, which moves every
later draft.

### D198

**A refused draft fails its page, not the push.** (`confed-core/src/sync/comment_push.rs`)

Refused by the server: this page's drafts stop here, as a failure of the push, not its end
— the rest of the push is still done and reported. The draft stays in the file.

### D199

**Storage links name a page by its current title on the server.**
(`confed-core/src/sync/convert.rs`)

The server's title, where the server has the page: links in storage name a page by the
title it has there now — a page renamed on the server, or by a move, before its base
caught up. The base's title only for a page the server listing does not have.

### D200

**Taken first, so nothing falls between two fetches.** (`confed-core/src/sync/fetch.rs`)

Taken before anything is asked, so nothing that changes while this fetch runs falls
between it and the next one.

### D201

**A lost cache costs bandwidth, not correctness.** (`confed-core/src/sync/fetch.rs`)

Losing the cache costs bandwidth, not correctness, so a store that will not open is a
reason to fetch more, not to fail.

### D202

**A page that left the scope would only be a frozen copy.**
(`confed-core/src/sync/fetch.rs`)

A tracked page that has left the part — moved out of the root's subtree, its label taken
off — is gone from this workspace, as if removed: a frozen copy nothing updates would be
worse.

### D203

**A page missing from one listing is not yet gone.** (`confed-core/src/sync/fetch.rs`)

A page missing from one listing is not yet gone: the listing pages through a live
collection, and a page trashed earlier in the order between two requests shifts the rest,
so one is skipped. Each such page — there are few — is asked for by itself, and only one
the server says is gone is marked deleted.

### D204

**Losing half a space at once is an outage, not a deletion.**
(`confed-core/src/sync/fetch.rs`)

…and more than half of what it tracks is far more likely another site behind the same URL,
or an outage that answers 200, than a space emptied. Nothing is marked, so the next pull
removes nothing.

### D205

**One write, so an interrupted fetch keeps the last listing whole.**
(`confed-core/src/sync/fetch.rs`)

What the listing says about every page goes in as one write: a first fetch of a large
space is thousands of rows, and a fetch stopped halfway leaves the previous listing whole.

### D206

**A page that is gone would fail every later fetch.** (`confed-core/src/sync/fetch.rs`)

Nothing is owed for a page that is gone: asking again would fail on every fetch from here
on.

### D207

**The queue outlives an interrupted run, so the marks can move.**
(`confed-core/src/sync/fetch.rs`)

Everything these checks found is in the queue, which outlives an interrupted run, so the
marks can move now.

### D208

**A stop finishes what is in flight and starts nothing new.**
(`confed-core/src/sync/fetch.rs`)

Once a stop is asked for, what is in flight is stored and nothing new is started. What was
not read stays queued for the next fetch.

### D209

**A list that could not be read stays owed.** (`confed-core/src/sync/fetch.rs`)

The body is in. A list that could not be read is still owed, and the queue is what
remembers that for the next fetch.

### D210

**Half a snapshot would restore as "this page has none".**
(`confed-core/src/sync/fetch.rs`)

The cache takes a snapshot only of what was read: one with a half missing would restore as
"this page has none".

### D211

**A name that cannot be a file is not tracked.** (`confed-core/src/sync/fetch.rs`)

The name becomes a path in the sidecar. One that cannot be a file there is not tracked: it
could be neither downloaded nor, later, safely removed.

### D212

**Two names differing in case are one file on some systems.**
(`confed-core/src/sync/fetch.rs`)

One name, one file: a server that lists a name twice is not followed into storing two —
nor, where file names ignore case, two names that differ only in it.

### D213

**A re-attached file is new, though its name is not.** (`confed-core/src/sync/fetch.rs`)

A file deleted and attached again is a new attachment under an old name: the copy in the
sidecar is still the old one's.

### D214

**The file decides where a comment sits.** (`confed-core/src/sync/inline_marks.rs`)

The file is authoritative for where the comment sits. A mark may start a character or two
late (it cannot open a line), so the stored text is kept when it still fits around the
mark.

### D215

**A mark is written only where its text sits verbatim.**
(`confed-core/src/sync/inline_marks.rs`)

A mark is written only where the anchor text sits verbatim. A fuzzy hit gives a start but
no trustworthy end, and the text it found may be markup in a preserved storage block; such
a comment stays in the sidecar. `apply` additionally refuses spans inside code and tags.

### D216

**Re-rendered only when there is nothing local to lose.** (`confed-core/src/sync/pull.rs`)

What the file was rendered from has changed — better conversion rules, or a mention that
can now be resolved — so the Markdown is out of date even though neither side moved.
Re-render it, but only when there is nothing local to lose: otherwise it would show up as
a change the user did not make. The body is required, since re-rendering from a
metadata-only record would write an empty page over a perfectly good file.

### D217

**Without a base record, local work cannot be told apart, so refuse.**
(`confed-core/src/sync/pull.rs`)

A file exists but confed has no base record for it — a rebuilt or deleted `.state.db`,
which is exactly what a fresh git clone looks like, since `.state.db` is git-ignored.
There is no base to compare against, so confed cannot tell whether the file holds unpushed
work. Refuse rather than overwrite it.

### D218

**Merging over conflict markers would let push upload them.**
(`confed-core/src/sync/pull.rs`)

A conflicted file holds the markers of the last merge. Merging over it again would take
the markers for local text — a "clean" merge that marks the page unchanged and lets push
upload them — so it waits for `confed resolve`, whatever the server did meanwhile
(`plan_pull` warns when it did).

### D219

**Pull makes the new copy, so the old one is redundant.** (`confed-core/src/sync/pull.rs`)

The destination copy is the fresh one — pull regenerates the comment sidecar and
re-downloads attachments under the new name — so the old copy is redundant rather than
lost.

### D220

**A path another page is taking over is never removed.** (`confed-core/src/sync/pull.rs`)

What every page in the space lays claim to. A rename leaves a file and a sidecar behind,
and they are removed — but never one that another page is taking over: when two pages swap
titles, one page's old path is the other's new one.

### D221

**One blocked page must not hold up the space.** (`confed-core/src/sync/pull.rs`)

Pass one: decide. A page whose local work would be clobbered is left as it is — named,
with why — and everything else is pulled: one such page must not hold up the rest of the
space.

### D222

**Old text must never be stamped with a new version.** (`confed-core/src/sync/pull.rs`)

Pages the listing has moved on whose body could not be fetched yet. What is stored for
them is the previous text, or none: writing it would stamp old content with the new
version, and nothing would ever notice. They stay as they are until a fetch brings the
body.

### D223

**Unsent comments are local work too.** (`confed-core/src/sync/pull.rs`)

Unsent comment work is local work too: a page deleted on the server is not removed with
its drafts unless told to.

### D224

**A file saved during the pull is local work.** (`confed-core/src/sync/pull.rs`)

The statuses were scanned before this pull fetched and downloaded what it needed, which
can take minutes. A file saved meanwhile is local work the plan never saw: it is left as
it is, and the next pull treats it as the local change it is. A page that moves is left to
the rename logic below: its old and new paths may be other pages' in this same pull.

### D225

**A guard: no page lands on another page's file.** (`confed-core/src/sync/pull.rs`)

A page that moves never lands on another tracked page's file that holds local work or that
stays where it is: the planner gives every page a name of its own, and this is the guard
should it not.

### D226

**The sidecar moves first, so an interrupted pull can finish.**
(`confed-core/src/sync/pull.rs`)

A page renamed on the server moves its file, and its sidecar goes ahead of it: the
attachments and unsent comment work in it are then where everything below looks for them,
and a pull cut short right here is finished by the next one. Unless the sidecar cannot
simply follow — pages that swap titles, or take over one another's, each want a directory
another still has. Whatever such a page finds at its new path is not its own, so nothing
there is taken for its attachments: they are all fetched again.

### D227

**Two files must never name one page.** (`confed-core/src/sync/pull.rs`)

The page is at its new path, so the file at the old one goes now: two files naming one
page is not a state to leave behind, should the rest of this pull not happen.

### D228

**A destructive flag still says what it discarded.** (`confed-core/src/sync/pull.rs`)

Say what was thrown away. A destructive flag is not a licence to be quiet about it.

### D229

**Sidecars change without the page changing.** (`confed-core/src/sync/pull.rs`)

Pages pull had nothing to write still need their sidecar looked after: the markup copy may
be missing (a workspace pulled by an older confed, or a deleted file), a page edited only
locally is exactly when an inline comment anchor moves — and files are attached and
removed, and comments added, edited and deleted, on the server without the page itself
changing.

### D230

**In a conflicted file, placing a comment would be a guess.**
(`confed-core/src/sync/pull.rs`)

The layer is re-placed after the merge. A conflicted file keeps only the user's drafts:
with two candidate texts for a span, placing a comment would be a guess.

### D231

**The base is the remote's text, so the local half gets pushed.**
(`confed-core/src/sync/pull.rs`)

The base is the remote rendering, not the merged file: the local half of the merge is an
edit on top of it, so the page is `Modified` and the next push sends it. Recording the
merged text would mark the page unchanged and leave that half on disk only, for a later
pull to overwrite.

### D232

**Download links are not stored, so they are asked for when needed.**
(`confed-core/src/sync/pull.rs`)

The state does not keep download links, so the page is asked for them — only when there is
something to download. What it answers is the newest word on its attachments, and the
state follows it first: a file deleted since the fetch is then not waited for forever.

### D233

**Only a copy confed wrote is confed's to remove.** (`confed-core/src/sync/pull.rs`)

Only a copy confed wrote is confed's to remove: untouched, or — when told to discard local
changes — edited since. A file it never wrote merely shares the name, and stays without a
word.

### D234

**One failed download must not stop the pull.** (`confed-core/src/sync/pull.rs`)

One file that will not come down is no reason to stop: the rest of the pull stands, and
the next one asks for this file again.

### D235

**Unsent work survives a refresh, except under `--reset`.**
(`confed-core/src/sync/pull.rs`)

Unsent work survives a refresh — except under `--reset`, where it is a local modification
like any other. A resolve request for a thread that is resolved by now, or gone, has
nothing left to do.

### D236

**A comment off the page is not found again by text.** (`confed-core/src/sync/pull.rs`)

Off the page as last synced: orphaned, not found again by text.

### D237

**`has_local_work` leaves out conflicted pages.** (`confed-core/src/sync/push.rs`)

Checked before `has_local_work`, which excludes conflicted pages: a conflict must be
reported to the user, not silently dropped.

### D238

**A conflict hunk is never uploaded, whatever the state says.**
(`confed-core/src/sync/push.rs`)

Whatever the recorded state, a body that still holds a conflict hunk is not uploaded: a
hand edit after `confed resolve` that left the markers behind would otherwise publish
them.

### D239

**Refused when the remote moved past the base.** (`confed-core/src/sync/push.rs`)

Optimistic concurrency: refuse when the remote moved past our base.

### D240

**Parents are created first and children deleted first.** (`confed-core/src/sync/push.rs`)

Creates run parent-first (shallower paths sort first); deletes run child-first so a parent
is never removed out from under its children.

### D241

**A new page's files wait for its id.** (`confed-core/src/sync/push.rs`)

A page this push creates has no id yet: its files are planned under an empty one, which
`push` fills in once the page exists, so they go up with the push that creates it.

### D242

**Uploading it would undo a deletion on the server.** (`confed-core/src/sync/push.rs`)

Not a new file: the copy of an attachment deleted on the server, which a pull has yet to
take away. Uploading it would quietly undo the deletion.

### D243

**A dry run promises nothing else will happen.** (`confed-core/src/sync/push.rs`)

A dry run that hides attachment and comment work is worse than no dry run: it reads as a
promise that nothing else will happen.

### D244

**Pages created together may link to each other.** (`confed-core/src/sync/push.rs`)

A page created here that links to another created after it went up with that link raw: now
that the other exists, it is linked.

### D245

**Files follow bodies, which keeps a dangling link brief.**
(`confed-core/src/sync/push.rs`)

Attachments after page bodies: a body that references a new file is uploaded first, so the
reference is never dangling for long.

### D246

**A server delete needs the explicit opt-in.** (`confed-core/src/sync/push.rs`)

Deleting an attachment removes content from the server, so it follows the same explicit
opt-in as deleting a page — and is reported as skipped rather than dropped on the floor.

### D247

**Not worth failing a push that went through.** (`confed-core/src/sync/push.rs`)

Not worth failing a push that went through: the list is owed, and the next fetch reads it.

### D248

**The base is what was sent, not what is on disk now.** (`confed-core/src/sync/push.rs`)

The base is what was sent. Should the file have changed since, that change is still owed,
and shows as one.

### D249

**Recorded first, so a lost answer cannot create the page twice.**
(`confed-core/src/sync/push.rs`)

Written before the request goes out, removed once its id is in the file: whatever happens
between — a lost answer, a kill — the next push knows a page may already exist.

### D250

**The base follows the page even if its labels fail.** (`confed-core/src/sync/push.rs`)

The page is updated: from here on the base must follow it, whatever happens to the labels,
or the next push would be refused as stale against a version it made itself.

### D251

**A full regeneration may rewrite untouched blocks, so it is said.**
(`confed-core/src/sync/push.rs`)

Falling back means the whole document is regenerated, so blocks the user never touched may
be rewritten. Say so rather than silently reformatting the page.

### D252

**A stale map is rebuilt before patching is given up.** (`confed-core/src/sync/push.rs`)

The map stored at pull no longer fits today's rendering of the base — a linked page
renamed, a mention now resolved, a newer converter. The map of that rendering does, so
patching is tried with it before giving up on it.

### D253

**Without its parent the page would land at the top of the space.**
(`confed-core/src/sync/push.rs`)

A parent page that does not exist yet — its create failed, or was left out of this push.
Created without it, the child would land at the top of the space.

### D254

**The server's answer names the space best.** (`confed-core/src/sync/push.rs`)

The server's answer names the space, when it does; else this workspace's. Not the larger
of the two strings.

### D255

**The id is written first: a page no file names is created twice.**
(`confed-core/src/sync/push.rs`)

The id goes into the file first. Everything after it can fail and be redone; a page the
file does not name would be created again.  The file is read again first: one saved while
the request was out is a newer edit, not what was sent. It keeps its text and gets only
the managed block, and the base stays what was sent, so the page reads as modified and the
edit goes up with the next push.

### D256

**Without a block map the next push only regenerates the body.**
(`confed-core/src/sync/push.rs`)

Only the block map comes of this; without one, the next push of the page regenerates its
body rather than patching it.

### D257

**An edited `page_id` is tampering, never a deletion.** (`confed-core/src/worktree.rs`)

Its file is there, naming another page: the `page_id` was edited by hand. That is
tampering, not a deletion — a deletion would be pushed with --allow-delete, and take the
real page down.

### D258

**After a rebuild the file claims its page.** (`confed-core/src/worktree.rs`)

A page a file already names — after `.state.db` was rebuilt, every file — is that file's
(`?`, which the next pull adopts), not a second, new page.

### D259

**Status compares hashes, so bodies stay unread.** (`confed-core/src/worktree.rs`)

Hashes and versions are all a status compares: the bodies stay unread.

## confed-dc

### D260

**The password's copy is wiped once sent.** (`confed-dc/src/admin.rs`)

The password's copy in the request body goes as soon as it is sent.

### D261

**Viewing a real page yields the session and changes nothing.** (`confed-dc/src/lib.rs`)

The page whose view gives a session is a real one; viewing it changes nothing.

### D262

**`~` is unreserved in a URL.** (`confed-dc/src/space.rs`)

`~` is unreserved in a URL, and a personal key starts with it.

## confed-tui

### D263

**Ctrl-C wins in every mode.** (`confed-tui/src/app.rs`)

Ctrl-C always wins, whatever mode we are in.

### D264

**A dropped push could leave a page nothing here knows of.** (`confed-tui/src/app.rs`)

A cancel asks the engine to stop at its next page boundary, as Ctrl-C does in the CLI.
Dropping the work instead could land between a page's request and its base record, leaving
the page pushed with nothing here knowing it.

### D265

**A dead worker must not freeze the TUI.** (`confed-tui/src/app.rs`)

The worker died without reporting: re-open the workspace so the TUI stays usable instead
of freezing with no state.

### D266

**The OS keyring blocks, so credentials are read before the event loop.**
(`confed-tui/src/lib.rs`)

Credentials are resolved out here: the OS keyring blocks, and the TUI must not stall its
own event loop on it. A workspace with no session still opens — browsing, diffing and
resolving are entirely offline.

### D267

**Windows reports both press and release.** (`confed-tui/src/lib.rs`)

Windows reports both press and release; only act on press.

### D268

**The harness never has a TTY on stdin.** (`confed-tui/src/lib.rs`)

The test harness never has a TTY on stdin, so this is the real path.

### D269

**Any other context would show differences nobody made.** (`confed-tui/src/pane.rs`)

The same context the file on disk was rendered with, so the diff shows real changes rather
than a difference in how the two sides were rendered.

### D270

**The mouse is left alone so the terminal can select and copy.**
(`confed-tui/src/term.rs`)

The mouse is deliberately not captured: the terminal's own selection and copy keep
working, which matters more here than click handling.

### D271

**Raw mode goes first, so a later failure leaves a usable shell.**
(`confed-tui/src/term.rs`)

Raw mode first — if anything below fails, the shell is at least usable.

### D272

**An unknown parent shows the page at the top, not hidden.** (`confed-tui/src/tree.rs`)

An unknown parent means the parent was not pulled: show it at the top level rather than
hiding the page.

### D273

**The confirmation line must never scroll away.** (`confed-tui/src/ui.rs`)

The plan scrolls; the line saying how to confirm it never does.

## confed

### D274

**Drop cannot await, so the deletion gets its own runtime.** (`confed/tests/e2e/live.rs`)

Drop cannot await: the deletion runs on a runtime of its own.

## Toolchain

### D275

**Fuzzing runs on nightly.** (`Makefile`)

cargo-fuzz needs the sanitizer flags only nightly accepts. Nothing that is built, tested or
released uses it: `make fuzz` is run by hand, and its crate is outside the workspace.

### D276

**Cargo features are trimmed to what is used.** (`Cargo.toml`)

chrono, futures, globset, proptest, rusqlite, sha2, tracing and zstd enable features by
default that confed does not use: WebAssembly clocks and SQLite, forked test processes, the
instrumentation macros, legacy zstd formats. Each is declared without them.

### D277

**Command handlers return `anyhow::Error`; the exit code comes from the typed error in it.**
(`confed-cli/src/output.rs`)

`anyhow` (MIT or Apache-2.0, already in the lock file, no dependencies of its own) lets a
handler say what it was attempting with `.context(…)`. `Failure::of` finds the
`ConfedError`, or the `ApiError` that maps to one, under the contexts: exit code, `kind` and
hint do not depend on how many there are.

### D278

**`confed-core` has one error type.** (`confed-core/src/error.rs`)

A variant of `ConfedError` stands for an exit code of the public contract, not for a
module. [CHOICE-0002](../choices/CHOICE-0002-one-error-type-in-core.md) has the
alternatives.

### D279

**A build script records the commit, the time and the compiler.** (`confed-cli/build.rs`)

`confed --version` prints them. A package from crates.io has no repository, so the commit
comes from the `.cargo_vcs_info.json` cargo puts in it; a copy of the crate inside another
repository reports `unknown`, not that repository's commit. The script runs again after a
commit and after a change in `confed-cli`, not after a change in another crate: the time is
exact for a clean build only. `SOURCE_DATE_EPOCH` sets it for a reproducible one.
