# confed-cloud

The Confluence Cloud client of [confed](https://github.com/hxmn/confed): pages, labels,
attachments, page and inline comments over REST v2, with REST v1 where v2 has no
equivalent (CQL search, users, groups), space creation, and space permissions or space
roles, whichever the site uses.

This crate is developed for confed and its API follows confed's needs; it is published
so `confed` can be installed from crates.io. Licensed under MIT or Apache-2.0.

## REST v1 routes still in use

Checked against a live Cloud site on 2026-12-01. The v1 `rest/api/content*` and
`rest/api/space*` routes answer with `Deprecation: Wed, 1 Mar 2023` and `Warning: 299
"Deprecated API, will be removed on Mon, 31 Mar 2025"`, and are still served. Each is used
only where v2 has no equivalent:

| Route | For |
|---|---|
| `rest/api/content/{id}/label` | adding labels (v2 can list them, not add them) |
| `rest/api/content/{id}/move/{position}/{target}` | moving and reordering pages |
| `rest/api/content/{page}/child/attachment`, `…/{id}/data` | uploading attachments and new versions (a part without a `Content-Type` is refused with 415 on `/data`) |
| `rest/api/content/{id}` | reading a page's history where v2 does not say |
| `rest/api/search` | CQL: comments and attachments changed since a mark, `--label`, `search` |
| `rest/api/user`, `rest/api/user/current`, `rest/api/user/memberof` | who is signed in, looking up people, their groups |
| `rest/api/group*` | groups and their members |
| `rest/api/space/{key}/permission*` | space permissions on a site without space roles |

A bad token gets 403 `Request rejected because caller cannot access Confluence` from v1
and 404 from v2; both read as an authentication failure.
