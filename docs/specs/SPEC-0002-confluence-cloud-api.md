# SPEC-0002: Confluence Cloud REST API

How Cloud behaves where its documentation is silent or says otherwise, as confed has met it. The code links
here, as in `SPEC-0002#s1`. Append new entries at the end and never renumber.
Supersedes [SPEC-0001](SPEC-0001-confluence-server-behaviour.md), with its two neighbours.

## The converter

### S1

**Cloud's selection text has plain spaces.**

Cloud matches `textSelection` against text with plain spaces where the page has non-breaking
ones, and refuses a selection with U+00A0 in it ("Can not create inline comment").

## The client contract, and the tests of the core

### S2

**A revoked token is answered with 403.**

Cloud answers a wrong or revoked API token with a 403 whose message is "caller cannot access
Confluence" or "not permitted to use Confluence". It is about the credential, not about a
permission. An ordinary missing permission is a 403 with other words.

### S3

**An unknown account id is answered with 400.**

"User not found" or "No user found with accountId(s)" comes with status 400, where a missing
group or space is a 404.

### S4

**Where an error body has its message.**

Cloud's v2 puts it in `errors[].title` and `errors[].detail`. Data Center uses `message`.
Validation errors on both are in `data.errors[].message.translation`.

### S5

**An attachment part needs a media type.**

Cloud refuses a new version of an attachment with 415 when the multipart part has no
`Content-Type`. A first upload without one is stored as `application/octet-stream` and gets
no preview.

### S6

**A site's address needs https and /wiki.**

Cloud redirects http to https, and the client drops the credential on the redirect, so every
request would fail as if a permission were missing. The root of the site, without `/wiki`,
answers every API call with a 404 that names no cause.

### S7

**Links in three shapes.**

A link in an answer is absolute, or relative to the site with the context path
(`/wiki/api/v2/pages?cursor=...`), or relative to the site without it
(`/download/attachments/...`, and the `url` of a search hit). The last kind has to be put
under the context path. Data Center does the same with a context path of its own.

### S8

**An upload is answered in two shapes.**

A new attachment is answered as `{ "results": [...] }`, a new version of an existing one as
the bare attachment object. Both flavors do this.

### S9

**CQL dates are in the searcher's time zone.**

A date literal in CQL is read in the time zone of the account that searches, which a client
cannot know. A relative age, `lastmodified >= now("-90m")`, uses the server's clock.

### S10

**What Cloud changes in what it is sent.**

Cloud stores ADF and renders storage format from it. A page link written by id
(`ri:content-id`) comes back as an empty `<ri:page />`, a link to nothing; one by title
(`ri:content-title`, `ri:space-key`) is kept. A macro's parameters were once seen in another
order after a push. Authors are account ids, where Data Center gives names. The page listing
carries no labels. The answer to a new inline comment has the selected text and the marker
ref, but not which occurrence was asked for or the text around it.

## The Cloud and Data Center clients

### S11

**Rate limit.**

Cloud counts requests against a budget over time and answers 429 when it is spent. Requests
are kept 200 ms apart by default, about five a second, so that a long pull avoids the limit
instead of only surviving it.

### S12

**What v2 cannot do.**

v2 has no endpoint for the current user, writing labels, uploading attachments, CQL search,
moving pages or the body of an old version. It also lists comments and attachments of one
page only, so what changed across a space is asked of CQL. REST v1, deprecated but still
served, does all of these; the routes in use are listed in `crates/confed-cloud/README.md`.

### S13

**A bad token looks like missing content.**

A wrong or revoked token is answered with 403 "Request rejected because caller cannot access
Confluence" by v1, and with 404 by v2, as if the space were not there. After a 404 on a page
listing the client therefore asks v1 who is signed in, and reports an authentication failure
when that is refused.

### S14

**Pages without a parent.**

A page created without `parentId` is put under the home page of the space, unless the
request has `root-level=true`. confed sends it, because a file at the top of the workspace
is a page at the top of the space.

### S15

**Comment listings hold only the top of each thread.**

`pages/{id}/footer-comments` and `inline-comments` leave out replies. Those are read from
each comment's `children`: footer replies nest to any depth, inline ones are one level deep.

### S16

**Deleting a comment leaves its replies.**

Cloud does not delete the replies of a deleted comment. They are deleted first, deepest
first; one that is already gone is fine. When the replies cannot be listed, the comment
itself is still deleted, since that is what was asked.

### S17

**A reply names only its parent.**

Creating a comment with both `pageId` and `parentCommentId` is refused with 400 "Must
specify one and only one". Replies in an inline thread are created through
`inline-comments`, not `footer-comments`.

### S18

**The selected text of an inline comment.**

Cloud compares the selection with the page's text after turning non-breaking spaces into
plain ones, so a selection holding U+00A0 is never found; it is sent with plain spaces. A
selection that is not found is answered with a bare 400 "Can not create inline comment", so
confed's error adds the text, its occurrence and the page.

### S19

**Resolving a comment.**

Footer and inline comments are both resolved, each through its own route, and the id does
not say which kind it is: the inline route is tried first, then the footer route on a 404 or
400. `{"resolved": true}` is enough on most sites; some insist on the full update, with the
next version and the body.

### S20

**Pages under something that is not a page.**

`parentId` can name a folder, whiteboard, database or embed; `parentType` says which. Such a
parent is not in the page listing, and a push must not send its id as a parent page, so the
page counts as top-level and the container is kept in fields of its own.

### S21

**Creating and finding spaces.**

An account that may not create spaces gets a 404, not a 403. Whether it may is read from
`rest/api/user/current?expand=operations`, which holds either `create_space` or `create` on
`space`. The space listing leaves out archived spaces unless asked with `status=archived`,
so a lookup by key asks twice.

### S22

**Space roles.**

`api/v2/space-role-mode` says whether a site assigns roles, grants permissions, or is in
transition; a site without role-based access answers 404, and grants permissions.
`role-assignments` takes an array, in which an entry without `roleId` takes the role away.

### S23

**Space permissions.**

v1 grants one operation per request, to a user by account id or a group by id. Anonymous
access is granted to a user whose identifier is the literal `anonymous`, and listed the same
way.

### S24

**Page sizes.**

v2 collections take a `limit` of at most 250; the v1 group routes take at most 200.

### S25

**Spaces have two names.**

v2 addresses a space by its numeric id and sends only that in its answers; people,
configuration, v1 and CQL use the key. Turning one into the other costs a request, so the
client remembers both directions.

### S26

**Old names for people.**

People are identified by account id. Content migrated from Server still mentions them by
userkey or username, and `rest/api/user` resolves those too.

## Workspace, state and files

### S27

**Label names are lowercase.**

Confluence stores a label name in lowercase: `Guide` is the label `guide`. confed lowercases
labels when it reads a page file; compared as written, a push would remove the label and add
it again.

### S28

**Labels change without a new page version.**

Adding or removing a label on the server does not create a new version of the page. A page
is behind when its labels differ from the base's, even at the same version.

## Fetch, pull, push and moves

### S29

**Attachments, comments and labels change without a new page version.**

Attachments and comments have versions of their own, and adding or changing one can leave
the page's version as it was; labels have none. A page listing therefore does not show such
a change, and Cloud's listing carries no labels at all. The same holds on Data Center,
except that its listing includes labels.

### S30

**An inline comment adds its marker to the body without a new version.**

Cloud puts the marker into the storage of the page's current version; Data Center saves a
new version. If a push copies a commented block from a copy without the marker, the server
orphans the thread, so confed takes new markers into its base before pushing a body.

### S31

**A comment is still "open" for a while after its marker is gone.**

After an update that removes a marker, Cloud goes on listing the comment as open. The marker
in the page body is the truth: without it, the comment is not on the page.

### S32

**The stored body is not the body sent.**

Cloud re-serializes what it takes in, for example with a macro's parameters in another
order. The response's body has to be read back, or a block nobody touched looks changed at
the next edit.

### S33

**A label cannot contain whitespace.**

Cloud splits such a label in two. The file would keep a label the page does not have.

### S34

**An update cannot make a page top-level.**

`parent_id` in a page update names a new parent; leaving it out means "unchanged", not
"none". To make a page top-level, it has to be moved beside one that already is.

### S35

**A page in a folder, whiteboard or database shows no parent page.**

It looks like a top-level page, but a page placed beside it lands in the same container.
What the container itself is under has to be asked for separately, container by container.

### S36

**People are named by account id.**

Cloud's listings and responses give the author of a page or comment as an account id, and
the name takes a request per person, which can fail (a deleted account, a missing
permission). Data Center gives names.

### S37

**A selection with a non-breaking space is refused.**

Cloud counts the occurrences of an inline comment's text with non-breaking spaces read as
plain ones, and refuses a selection that contains one. Data Center keeps them apart.

### S38

**A page update needs the body even for a new title or parent.**

Labels are the only change that can be made without sending the body and without saving a
new version.

### S39

**Inline comment threads are one level deep.**

A reply to a reply has to be posted to the root of the thread, as the web UI does.

### S40

**A file dropped into a comment belongs to the comment.**

It is not among the page's attachments, though the comment's storage refers to it the same
way.

### S41

**A page listing is not a snapshot.**

The listing is read page by page from a live collection. A page trashed earlier in the order
between two requests shifts the rest, and one that still exists is skipped. Archived pages
leave the listing of current pages.

## The commands

### S42

**A page in a folder shows no parent page.**

The listing gives a page inside a folder, whiteboard or database no parent page, just like a
page at the top of the space. Before or after it is a place inside that folder, so it does
not count as a sibling when `mv --position` places a top-level page.

### S43

**An inline comment thread is one level deep.**

A reply to a reply is stored under the root of the thread, so the parent the server reports
can differ from the one asked for; `comment reply` shows both. Only the root of a thread
carries the anchor.

### S44

**Cloud authenticates an API token with the account's email.**

Cloud takes basic auth with the email and an API token, so an email is always required. Data
Center takes a personal access token as a bearer token, with no username, or basic auth with
a username.

## The instance, space and admin commands

### S45

**A group's member listing trails a change.**

After a member is added or removed, Cloud's listing of the group can show the old members
for a second or more. confed reads the listing back until it shows the change, up to five
more times one second apart, and then reports it as it is.

## The terminal views, and the tests of the binary

### S46

**Group listings trail a change.**

Cloud's listing of a group's members shows a change only after a second or a few. The
listing of groups goes on showing a deleted group for a while, and the group picker, which
is a search, for longer. A client that confirms a change has to read again until it shows.

### S47

**Search sees a new comment late.**

A new comment appears in CQL search after 12 seconds to more than three minutes (seen
2026-12-01). A fetch therefore reaches back past its last check, and a later one finds what
an earlier one missed.

### S48

**The rate limit is a budget over time.**

A clone of about 600 pages gets no 429 on a quiet site, and a dozen after two other clones
in the same hour (seen 2026-12-01). What must hold is that the requests are retried and the
clone succeeds.

### S49

**Any storage write changes some ADF attributes.**

After a page is written in the storage format, its ADF has new `localId`s, and TOC, children
and anchor macros get a `_parentId` naming the page's parent. A plain REST write does the
same (seen 2026-12-01), so a comparison of two versions leaves these keys out.

### S50

**A space is deleted in the background.**

The DELETE answers before the space is gone. The v2 listing keeps showing it, as `current`,
for minutes after `rest/api/space/{key}` in v1 answers 404 (seen 2026-12-01), so v1 is the
one to ask.

### S51

**A v2 `next` link starts at the site's root.**

`_links.next` is a path such as `/wiki/api/v2/...`, while the base URL already ends in
`/wiki`. The prefix has to go before the two are joined.
