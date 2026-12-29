# SPEC-0001: Confluence server behaviour

Status: superseded by [SPEC-0002](SPEC-0002-confluence-cloud-api.md),
[SPEC-0003](SPEC-0003-confluence-data-center-api.md) and
[SPEC-0004](SPEC-0004-confluence-storage-format.md). The code no longer links here.

What Confluence Cloud and Data Center do that their documentation does not say, or that
confed has to work around. The code carries the bold line and a link here, as in
`SPEC-0001#s7`. Append new entries at the end and never renumber.

## confed-api

### S1

**Cloud's 403 for a bad token means the credential, not a permission.**
(`confed-api/src/error.rs`)

Cloud answers a wrong or revoked API token with a 403 that says the caller cannot use
Confluence at all: the credential, not a permission.

### S2

**Confluence answers some writes to deleted content with a 400.**
(`confed-api/src/error.rs`)

Confluence answers some writes to deleted content with a 400 that says so, rather than a
404.

### S3

**Cloud answers an unknown account id with a 400.** (`confed-api/src/error.rs`)

Cloud answers an account id nobody has with a 400 too: a person not found, as a group or
space would be.

### S4

**Cloud's https redirect drops the credential, and its API is only at /wiki.**
(`confed-api/src/http.rs`)

Cloud redirects http to https, and the redirect drops the credential: every request would
then fail as if it had no permission. And Confluence on a Cloud site is always at /wiki:
the site's root answers every API call with a 404 that names no cause. Both are said here
instead, with the address to use.

### S5

**Plugin endpoints run the XSRF check on JSON writes unless told not to.**
(`confed-api/src/http.rs`)

Plugin REST endpoints (Data Center's inline comments) run Confluence's XSRF check on JSON
writes unless told not to.

### S6

**The web action answers in JSON only to an XHR.** (`confed-api/src/http.rs`)

As the browser sends it: an XHR, which the action answers in JSON.

### S7

**Cloud refuses a new attachment version whose part has no type.**
(`confed-api/src/http.rs`)

Cloud refuses a new version of an attachment whose part has no type (415), and stores a
first upload without one as `application/octet-stream`, with no preview.

### S8

**Both flavors require this header on non-GET REST calls.** (`confed-api/src/http.rs`)

Required by both flavors for any non-GET REST call.

### S9

**Cloud answers under /wiki, Data Center at the context root.** (`confed-api/src/lib.rs`)

Cloud sites answer under /wiki; DC installs answer at the context root.

### S10

**A short page ends the collection; `_links.next` is only a hint.**
(`confed-api/src/paginate.rs`)

A short page is the end of the collection on every Confluence version we support;
`_links.next` is only a corroborating hint.

### S11

**Download links can omit the context path.** (`confed-api/src/wire/mod.rs`)

The link dropped the context path (`/wiki`, `/confluence`, …); put it back.

### S12

**A reply in an inline thread carries no anchor of its own.**
(`confed-api/src/wire/v1.rs`)

A reply in an inline thread is inline too, but the anchor is the thread's: its own
`inlineProperties` are empty.

## confed-cli

### S13

**Cloud answers an unknown user with a 400.** (`confed-cli/src/commands/admin.rs`)

Somebody the server does not know is named as such (exit 6, `kind` unknown_user), not a
raw answer. Cloud says so with a 400.

### S14

**A member listing answers only for a group that exists.**
(`confed-cli/src/commands/admin.rs`)

A member listing answers only for a group that is there.

### S15

**Cloud's membership listing trails a change by a few seconds.**
(`confed-cli/src/commands/admin.rs`)

Cloud's membership listing trails a change by a second or few: read it back until it shows
the change, for a few seconds at most.

### S16

**Inline threads are one level deep, so replies sit under the root.**
(`confed-cli/src/commands/comment.rs`)

What was posted, under the parent the server keeps: an inline thread is one level deep, so
a reply to a reply sits under the thread root.

### S17

**Cloud needs an email beside the token; Data Center takes a bearer PAT.**
(`confed-cli/src/commands/init.rs`)

Cloud always needs an email alongside the API token; DC uses a bearer PAT.

### S18

**Sibling order lives only on the server.** (`confed-cli/src/commands/mv.rs`)

Order among siblings lives only on the server, and a push does not carry it: it is made
there, now, or not at all.

### S19

**Confluence shows the title above the body, so no heading repeats it.**
(`confed-cli/src/commands/new.rs`)

Empty: Confluence shows the title above the body, so a heading repeating it would show it
twice.

### S20

**Mentions carry a userkey on Data Center, an account id on Cloud.**
(`confed-cli/src/commands/user.rs`)

The id a mention carries: the userkey on Data Center, the account id on Cloud.

### S21

**Only Data Center reports its version.** (`confed-cli/src/commands/whoami.rs`)

Only Data Center says (anonymously, from its applinks manifest); its inline comments rely
on an API that may change between releases.

## confed-cloud

### S22

**Cloud's rate limit: about five requests a second avoids 429s.**
(`confed-cloud/src/lib.rs`)

Cloud counts requests against a rate limit: kept to about five a second, a long pull
avoids 429s instead of only surviving them.

### S23

**Some tenants insist on the full update payload.** (`confed-cloud/src/lib.rs`)

Some tenants insist on the full update payload (version + body).

### S24

**v2 has no current-user endpoint.** (`confed-cloud/src/lib.rs`)

v2 has no current-user endpoint; v1 is the only way to identify ourselves.

### S25

**Cloud identifies everybody by account id.** (`confed-cloud/src/lib.rs`)

Cloud identifies everybody by account id; the other forms only appear in content migrated
from Server, which Cloud resolves the same way.

### S26

**v2 answers a bad token with 404, as if the space were missing.**
(`confed-cloud/src/lib.rs`)

A v2 route answers a wrong or revoked token with 404, as if the space were not there: ask
who we are, and say so if nobody.

### S27

**Without `root-level` Cloud puts the page under the home page.**
(`confed-cloud/src/lib.rs`)

A page with no parent goes at the top of the space, where its file is: without
`root-level`, Cloud puts it under the space's home page.

### S28

**v2 has no move endpoint; v1's is still served.** (`confed-cloud/src/lib.rs`)

v2 has no reorder/move endpoint; the v1 move API is still served on Cloud.

### S29

**v2 has no label write API.** (`confed-cloud/src/lib.rs`)

v2 exposes no label write API.

### S30

**v2 is read-only for attachments.** (`confed-cloud/src/lib.rs`)

v1 multipart: v2 is read-only for attachments.

### S31

**v2 lists attachments page by page only.** (`confed-cloud/src/lib.rs`)

As for comments: v2 lists attachments page by page only.

### S32

**Cloud lists only thread roots; replies are each comment's children.**
(`confed-cloud/src/lib.rs`)

Cloud lists only the top of each thread under the page: replies are each comment's
`children`, footer replies to any depth, inline ones one level deep.

### S33

**v2 lists comments page by page only.** (`confed-cloud/src/lib.rs`)

v2 lists comments page by page only; CQL, still served by v1, is the one query that spans
the space.

### S34

**Cloud refuses `pageId` beside `parentCommentId`.** (`confed-cloud/src/lib.rs`)

A reply names its parent and nothing else: Cloud refuses `pageId` beside `parentCommentId`
(400 "Must specify one and only one").

### S35

**Cloud refuses a selection holding U+00A0.** (`confed-cloud/src/lib.rs`)

Cloud matches the selection against text with plain spaces where the page has non-breaking
ones, and refuses one holding U+00A0.

### S36

**Inline replies live in the inline API and name only their parent.**
(`confed-cloud/src/lib.rs`)

An inline thread's replies live in the inline API, and name only their parent.

### S37

**A comment id does not say which kind it is.** (`confed-cloud/src/lib.rs`)

The id does not say which kind the comment is: an inline thread, or a footer comment,
which Cloud resolves too, through its own route.

### S38

**Deleting a comment on Cloud leaves its replies.** (`confed-cloud/src/lib.rs`)

Deleting a comment leaves its replies on Cloud: they go first, deepest first. A reply
nobody can list is still not a reason to keep the comment asked to go.

### S39

**v2 has no CQL search.** (`confed-cloud/src/lib.rs`)

CQL search never made it to v2.

### S40

**v2 cannot return a historical body.** (`confed-cloud/src/lib.rs`)

v2 can list versions but cannot return a historical body.

### S41

**Cloud's "you may not create spaces" is a 404.** (`confed-cloud/src/space.rs`)

Cloud's "you may not create spaces" is a 404.

### S42

**v2 pages name their author only by account id.** (`confed-cloud/src/v2.rs`)

v2 only exposes account ids on pages; the display name would cost an extra user lookup per
page, so callers resolve it lazily if they care.

### S43

**Cloud's v2 create ignores a version message.** (`confed-cloud/tests/live.rs`)

Pages, at the top of the space when there is no parent (L1). (Cloud's v2 create ignores a
version message: checked 2026-12-01.)

## confed-converter

### S44

**The Cloud editor puts `containerLevel` on every panel.**
(`confed-converter/src/macros.rs`)

Admonitions carry an optional title, rendered as a bold first line. `containerLevel`,
which the Cloud editor puts on every panel it makes, is layout: kept on patch, not shown.

### S45

**Confluence stores a bare address as text, so autolinks are off.**
(`confed-converter/src/mdblock.rs`)

Off: a bare `www.example.com` or `bob@example.com` is text, as Confluence stores it. Only
`<…>` autolinks and `[…](…)` are links, and links come down from Confluence written as
those.

### S46

**The server matches selections with U+00A0 kept.** (`confed-converter/src/selection.rs`)

The converter reads `&nbsp;` as a plain space; the server's text keeps U+00A0, and the
selection has to match it.

### S47

**The server counts occurrences in its own text.** (`confed-converter/src/selection.rs`)

The server counts its own string, so count exactly what is sent.

### S48

**Cloud's numbered rows put the number in a cell of its own.**
(`confed-converter/src/to_markdown.rs`)

A numbered-rows table (Cloud) puts the row's number in a cell of its own before the
others: presentation, not a column.

### S49

**Cloud gives a task without an id no new one.** (`confed-converter/src/to_storage.rs`)

A ticked or edited task keeps its id (and uuid): Cloud does not give a task without one a
new id.

## confed-core

### S50

**The web move action answers before it is done, whatever it did.**
(`confed-core/src/crossmove.rs`)

Trust nothing but the pages themselves: the web action Data Center falls back to answers
with a web page whatever it did, and finishes the move in the background, after it has
answered.

### S51

**Confluence keeps label names lowercase.** (`confed-core/src/frontmatter.rs`)

Confluence keeps label names lowercase: `Guide` is the label `guide`, and comparing as
written would remove it.

### S52

**Inline threads are one level deep.** (`confed-core/src/sync/comment_push.rs`)

Inline threads are one level deep: a reply to a reply goes to the thread, as the web UI
does it.

### S53

**A page's version says nothing of its attachments or comments.**
(`confed-core/src/sync/fetch.rs`)

A page's version says nothing about its attachments or its comments, so each has a mark of
its own: when they were last known to be current. The cache carries both too, for what is
restored from it.

### S54

**A page in a folder lists with no parent page.** (`confed-core/src/sync/fetch.rs`)

Which pages sit in a folder (or whiteboard, database): they list with no parent page, but
are not at the top of the space, and a page placed beside one would land in its container.

### S55

**An archived page leaves the listing of current pages.**
(`confed-core/src/sync/fetch.rs`)

Archived too: it leaves the listing of current pages, and a fresh clone does not have it.

### S56

**Cloud's listing carries no labels.** (`confed-core/src/sync/fetch.rs`)

A listing without labels (Cloud's) keeps the ones stored.

### S57

**Attachments and comments leave the page's version alone.**
(`confed-core/src/sync/fetch.rs`)

Attachments and comments of the pages whose body is current. Adding or changing either
leaves the page's version alone, so the listing cannot show it: ask the server which pages
had one touched since the mark, and read those again — and every page no mark vouches for.

### S58

**A label change makes no new version.** (`confed-core/src/sync/fetch.rs`)

Pages asked for by name have their labels read too: a label changes without a new version,
so the listing cannot show it.

### S59

**A new inline comment changes Cloud's body without a new version.**
(`confed-core/src/sync/fetch.rs`)

A new inline comment puts its marker into the body, on Cloud without a new version: the
base takes it in, or the next push of an edit anywhere on the page would drop it.

### S60

**Cloud says `open` for a while after its marker is gone.**
(`confed-core/src/sync/fetch.rs`)

A comment whose marker the page as last synced does not have is not on the page, whatever
the server calls it: Cloud says `open` for a while after a push took its marker away.

### S61

**A server move need not raise the version.** (`confed-core/src/sync/pull.rs`)

A move or a rename on the server need not raise the version, so the page is neither behind
nor diverged — but where it sits is remote work all the same. A clean page follows it: the
file moves and `parent_id` with it. Left alone, the file would keep the old parent, and
the next push of the page would move it back.  A page with local edits follows it too,
through a merge: the body is the base's on the server's side, so the edit is kept whole,
and the place is the server's. Left `modified`, the push that sends the edit would move
the page back.

### S62

**Labels change without a new version.** (`confed-core/src/sync/pull.rs`,
`confed-core/src/worktree.rs`)

Labels change on the server without a new version, so no listing shows it: a page named in
the scope, and every page under `--force` or `--reset`, has its labels read again.

Labels change on the server without a new version: the page is behind when the server's
labels are not the base's, at its version.

### S63

**Cloud's page update wants a body, a label change does not.**
(`confed-core/src/sync/push.rs`)

A change of labels alone leaves the body as it was: no body goes up for it, and no version
is saved. (A title or parent change still sends the body: Cloud's page update wants one.)

### S64

**Cloud adds comment markers without a new version.** (`confed-core/src/sync/push.rs`)

Markers somebody added since the base was recorded — on Cloud with no new version to say
so — are taken in first, so the blocks this push copies carry them.

### S65

**Labels alone are no new version.** (`confed-core/src/sync/push.rs`)

Labels alone are no new version: they are added and removed, and the page is left at the
version it has.

### S66

**An update can name a new parent, but not none.** (`confed-core/src/sync/push.rs`)

`parent_id` taken out of the file: the page goes to the top of the space. An update can
only name a new parent, not none, so it is moved beside a top-level page instead.

### S67

**A page in a folder shows no parent page.** (`confed-core/src/sync/push.rs`)

A page in a folder shows no parent page either; beside it is in it.

### S68

**Cloud keeps a comment's files on the comment.** (`confed-core/src/sync/sidecar.rs`)

On Cloud a file dropped into a comment is the comment's, not the page's: confed does not
download it, but it is there.

### S69

**Data Center 9.5.4 finishes a move late and fixes links silently.**
(`confed-core/tests/cross_space.rs`)

As Data Center 9.5.4 does: the move finishes late, and fixes the links around it in place,
with no new version.

### S70

**Data Center leaves the marker of a deleted comment in the page.**
(`confed-core/tests/sync_scenarios.rs`)

Data Center leaves the marker in the page; it is now an orphan.

## confed-dc

### S71

**Data Center refuses a group without `type`.** (`confed-dc/src/admin.rs`)

The server reads the body as a typed entity and refuses it without `type`.

### S72

**An unknown group is listed with no members.** (`confed-dc/src/admin.rs`)

The member listing answers a group that does not exist with no members; only the group
itself tells the two apart.

### S73

**Data Center 9.1 names a user only by userkey.** (`confed-dc/src/admin.rs`)

A 9.1 server names a user only by userkey: look each one up once, for the name to show and
the username to name them by.

### S74

**`above` is unconfirmed; the read-back catches a wrong guess.** (`confed-dc/src/lib.rs`)

Not yet seen in a browser's request; a wrong guess is caught when the page is read back.

### S75

**The web dialog's own polling pace.** (`confed-dc/src/lib.rs`)

The dialog's pace: five quick looks, then every half second.

### S76

**Struts' own answer for a missing action.** (`confed-dc/src/lib.rs`)

Struts' own answer for an action that is not there.

### S77

**Data Center takes exactly one, and mentions carry the userkey.**
(`confed-dc/src/lib.rs`)

Data Center takes exactly one of these, and userkey is what mentions in page content
carry.

### S78

**Data Center profiles live at the username.** (`confed-dc/src/lib.rs`)

Data Center profiles live at a tilde-prefixed username, not at the opaque key the markup
uses.

### S79

**Re-parenting is a content update and needs a version bump.** (`confed-dc/src/lib.rs`)

Re-parenting is a normal content update with new ancestors, which means it needs a version
bump like any other edit.

### S80

**Sibling order needs a move endpoint.** (`confed-dc/src/lib.rs`)

Sibling ordering needs a move endpoint: the REST one where there is one, else — Data
Center — the web UI's, as for a move between spaces.

### S81

**Attachments are deleted through the content endpoint.** (`confed-dc/src/lib.rs`)

Attachments are content, so they are deleted through the content endpoint.

### S82

**A new comment has no `extensions`.** (`confed-dc/src/lib.rs`)

A freshly created comment has no `extensions`, so it always parses as a footer comment —
which is exactly what this endpoint creates.

### S83

**The page view's own request.** (`confed-dc/src/lib.rs`)

The page view's own request (fixtures/dc-inline/create.request.json), less the author
fields the server takes from the credentials.

### S84

**The page view sends the whole comment back.** (`confed-dc/src/lib.rs`)

The page view sends the whole comment back; rebuild it from REST v1.

### S85

**Data Center has no history endpoint.** (`confed-dc/src/lib.rs`)

No history endpoint: walk back from the current version.

### S86

**A create does not name the home page.** (`confed-dc/src/space.rs`)

The answer names the home page only when asked to expand it, which a create does not take:
read the space back for it.

## confed

### S87

**`next` is a path from the site's root.** (`confed/tests/live_cloud.rs`)

`next` is a path from the site's root, `/wiki/api/v2/…`.

### S88

**Cloud's index can take minutes to show a new comment.**
(`confed/tests/live_comments.rs`)

Cloud's search index takes a while to see a new comment — from 12 s to over three minutes,
seen 2026-12-01; each fetch reaches back 15 minutes past its last check for that, so a
later one finds it.

### S89

**Cloud's rate limit is a budget over time.** (`confed/tests/live_sync.rs`)

Cloud's rate limit is a budget over time, not a rate: a clone like this one is answered no
429 on a quiet site, and a dozen after two others in the same hour (seen 2026-12-01). What
must hold is that confed rides them out — the clone above succeeded — and says so.
