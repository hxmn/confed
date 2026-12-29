# SCENARIO-0033: Every endpoint against a live Cloud site

A maintainer runs every endpoint `confed-cloud` calls once against a throwaway Cloud site, to check
the mock servers of the other scenarios against the real one: `make test-live-cloud`, with the site
named in `CONFED_LIVE_CLOUD_URL`, `CONFED_LIVE_CLOUD_USER` and `CONFED_LIVE_CLOUD_TOKEN`
(`docs/scenarios/SCENARIO-0001-live-cloud.md`). Without them the tests say `skipped` and pass.

- Everything happens in one `CFT*` space, made for the run and deleted when it ends, also on a
  panic. Nothing about the site is printed beyond what a failed assertion needs.
- The walk covers people, spaces, pages, versions, labels, moves, attachments, comments, search,
  folders, roles, permissions and groups. Every answer parses.
- What the other scenarios claim about Cloud holds: a page without a parent is at the top of the
  space, a stale update is a conflict, a new attachment version is accepted, replies name only their
  parent, text with a non-breaking space is found, both kinds of comments resolve, and replies go
  with their comment.
- Steps on features a site may lack, folders and roles, are skipped there. Search answers are
  checked but not their hits, since the index lags. A new group's member may take seconds to show.
- A bad token is an authentication failure on v1 and v2 alike; a missing page is "not found".
