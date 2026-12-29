# SPEC-0003: Confluence Data Center REST API

How Data Center behaves where its documentation is silent or says otherwise, as confed has
met it, mostly on 9.x. The code links
here, as in `SPEC-0003#s1`. Append new entries at the end and never renumber.
Supersedes [SPEC-0001](SPEC-0001-confluence-server-behaviour.md), with its two neighbours.

## The converter

### S1

**An inline comment's selection is matched against the server's text.**

Data Center checks `originalSelection`, `matchIndex` and `numMatches` against its own text
of the page and answers a mismatch with 412. That text keeps U+00A0, so the selection must
have it where the page does, and occurrences are those of exactly the string that is sent.
Macro parameters and code cannot hold a marker, and no selection crosses a block.

## The client contract, and the tests of the core

### S2

**A write to deleted content can be answered with 400.**

Some writes to content that is gone return a 400 whose body contains `content.doesnt.exist`,
instead of a 404.

### S3

**The XSRF check on writes.**

Uploads, plugin endpoints (`rest/inlinecomments`) and web actions check for XSRF.
`X-Atlassian-Token: no-check` is the documented way for a script to pass. Some servers do
not honour it for web forms; those need the session's cookie and its `atl_token`. A web
action answers in JSON when it is called as an XHR (`X-Requested-With`).

### S4

**Writes answered with no body.**

Some writes are answered with 204 and an empty body. It is read as JSON `null`.

### S5

**The end of a v1 listing.**

v1 listings are paged with `start` and `limit`. A page with fewer results than asked for and
no `_links.next` is the last one. A short page that has a next link is not: the server may
cap the page size.

### S6

**Searching for people.**

`rest/api/search/user` is missing from older Data Center releases, which answer the general
`rest/api/search` with `type = user` instead. The missing endpoint is a 404 or a 400.

### S7

**What makes a v1 comment inline.**

Nothing but the presence of `extensions.inlineProperties` tells an inline comment from a
page comment. A reply in an inline thread has the object too, but empty: the anchor belongs
to the comment that starts the thread.

### S8

**Two kinds of 404.**

A 404 for content that is missing has Confluence's JSON error body, with `statusCode`. A 404
for an endpoint that is missing has `null for uri`, or no such JSON. That is how the move
endpoint is probed: a request to move content 0 under content 0 can move nothing, names no
real page, and its error says whether the endpoint exists. A 405 also means that it does
not.

### S9

**Inline comments and moves between spaces.**

A new inline comment is refused (412) when the number of occurrences the client gives is not
the server's own count. Deleting a comment deletes its replies and leaves its marker in the
page. A move between spaces keeps links working: a link by title that resolved in the old
space gets a space key where it needs one, and 9.5.4 does this without a new version.

## The Cloud and Data Center clients

### S10

**Page size.**

v1 collections are asked for 100 items at a time. Requests for 200 and more time out on
older instances.

### S11

**The inline-comment API.**

REST v1 cannot create, reply to or resolve inline comments. The page view uses a private
API, `rest/inlinecomments/1.0`, which is undocumented and may change in any release. Request
shapes come from captures of 9.5.4 in `crates/confed-dc/tests/fixtures/dc-inline`:
`serializedHighlights` holds DOM positions only a browser has, and an empty list is
accepted; the author fields can be left out; a resolve wants the whole comment sent back.
Every field of an answer is treated as optional, and a server of another major version gets
a warning in the log.

### S12

**Links in an inline comment.**

The inline-comment API answers 500 to a body with `<ac:link>`, which is how mentions and
page links are written. The comment is created with the text a reader would see in their
place, and its real body is put right after through the content API, which takes storage
format as it is. If that second step fails, the comment exists all the same, so the create
succeeds with a warning that names the command to repair it.

### S13

**Moving pages through the web UI.**

Data Center's REST API has no move to another space, nor a place among siblings. The "Move
page" dialog posts to `pages/movepage.action`, which keeps the page's id and history. It is
undocumented; the form is the one a 9.5 browser was seen to send: `pageId`, `spaceKey`, the
new parent by title in `targetTitle`, `position`, `mode=ASYNC` and `atl_token`. The
positions `above` and `below` have not been seen in a browser's request, so the caller reads
the page back to check.

### S14

**Web actions need a session.**

Web actions check for XSRF. `X-Atlassian-Token: no-check` lets a script through on some
servers; others also want the `atl_token` of a session and its cookie, which viewing a page
gives, as it does in a browser. A refusal is a 403 page titled "Session Expired".

### S15

**Background tasks.**

The web move and the deletion of a user answer with the id of a task before anything has
happened. `rest/api/longtask/{id}` is read as the move dialog of 9.5.4 reads it
(`page-move-resources.js`): failed as soon as `successful` is false, with the last message's
`translation` as the reason, and done when `percentageComplete` reaches 100. Other fields,
such as `finished`, are not relied on.

### S16

**Asking whether pages can be moved.**

The web move action checks for XSRF before it looks for the page, so asking it to move page
0, which does not exist, shows whether a script gets past the check and cannot move
anything. A 405, or Struts' "no Action mapped", means there is no such action. Any other 404
may mean that or the missing page, and counts as unknown.

### S17

**Names for people.**

`rest/api/user` takes exactly one of `key`, `username` and `accountId`. Mentions in page
content carry the userkey, while profile pages are at the username, `display/~{username}`.

### S18

**Version history.**

`rest/api/content/{id}/version` is missing on some releases; 9.5.4 answers 404.
`rest/experimental/content/{id}/version` is tried next, and failing that the versions are
read one at a time, back from the current one, with `status=historical`, until one is no
longer kept. So only a 404 for the page itself means that the page is missing.

### S19

**Creating and finding spaces.**

The answer to a create does not name the home page the server made, so the space is read
back. `rest/api/space/{key}` answers for archived spaces too, which the listing does not
unless asked.

### S20

**Asking whether spaces can be created.**

No REST call says whether an account holds the global "Create Space" permission. The create
endpoint checks the permission before the key, so a create with the key `!`, which no server
accepts, is answered with 403 when the permission is missing and 400 when it is there.
Nothing can be created that way.

### S21

**Administration APIs by release.**

Users and groups can be administered through `rest/api/admin/*` since 8.4, and space
permissions through `rest/api/space/{key}/permissions` since 9.1. A 9.1 server names a user
in the permission list only by userkey, so each one is looked up once for a name.

### S22

**Creating a group.**

The body is read as a typed entity: without `"type": "group"` it is refused with 400.

### S23

**Members of a missing group.**

The member listing of a group that does not exist is an empty list, not a 404. When there
are no members, the group itself is asked for.

### S24

**Comments and attachments are content.**

Both are edited or deleted through `rest/api/content/{id}`, like pages, and inline comments
too, although only the private API can create those.

## Fetch, pull, push and moves

### S25

**The web move action answers before the move is done.**

Without a REST move endpoint, a page can be moved to another space only through the web UI's
action (`pages/movepage.action`). It answers with a web page whatever it did, and moves the
pages in a background task afterwards.

### S26

**A 404 from the move endpoint has two meanings.**

Either the page or its target is gone, or the server has no such endpoint. Asking for both
pages tells the two apart.

### S27

**Moving a page can change other pages without a new version.**

Confluence's link refactoring rewrites links to a moved page in the storage of the linking
pages, and does not always save a new version. Only comparing the bodies shows it, and a
cache that keys bodies by version must be told.

## The commands

### S28

**Page URLs.**

Data Center serves from the host's root or any context path, and Cloud from `/wiki`, so a
URL is read from its `spaces` or `display` segment on. `/display/KEY/Title` writes a space
in the title as `+`.

### S29

**Only Data Center reports its version.**

Data Center gives it anonymously in its applinks manifest; Cloud gives none. `whoami` shows
it because inline comments on Data Center depend on an API that may change between releases.

## The instance, space and admin commands

### S30

**The key of a personal space is `~` and an id of its owner.**

On older Data Center spaces the id is the username; on newer ones it is the user key, a long
hexadecimal string. On Cloud it is the account id, which is long hexadecimal or contains a
colon. confed takes an id with a colon, or of 20 or more hexadecimal digits, for an opaque
id rather than a name.

## The terminal views, and the tests of the binary

### S31

**An inline comment makes a new page version.**

When an inline comment is created, Data Center 9.5 wraps the selection in a marker and saves
the page as a new version. A client has to adopt that version, or its next push conflicts.

### S32

**Comments and attachments do not change the page's version.**

A comment that is edited, or a file that is attached, in the web UI leaves the page's
version alone. Only a CQL search by type and `lastmodified` shows it. No search shows what
was deleted; that takes a listing of the page.

### S33

**A personal space is keyed by the user key.**

On newer Data Center versions the key of a personal space is `~` and its owner's user key,
not the username.

### S34

**What the group and permission routes answer.**

`rest/api/group/{name}/member` answers an empty list, not 404, for a group that does not
exist. `rest/api/space/{key}/permissions` names a user by `userKey` alone (seen on 9.1), so
the name takes another request.

### S35

**How a space is created.**

A 9.5 server checks the permission first (403), then the key, then the name (400), and gives
the reason in `data.errors[].message.translation`. A successful answer names the home page
only as an expandable link.

### S36

**Moving pages without the REST route.**

A Data Center without `PUT rest/api/content/{id}/move/{position}/{target}` answers 404 to
it, and `POST pages/movepage.action`, the web UI's action, does the move. It takes the new
parent by space and title, answers before the move is done, and names a long task to poll.
Its XSRF check may pass `X-Atlassian-Token: no-check`, want a session's `atl_token` with its
cookie, or refuse scripts. A probe names a page or a target with id 0, which cannot exist,
so it writes nothing.
