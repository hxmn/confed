# SCENARIO-0001: A live Confluence Cloud site

confed's offline suite tests `confed-cloud` against fixtures and a mock we wrote. The live
suite checks those against Atlassian's real servers. It runs **locally**, by hand — before
a release that touches `confed-cloud`, `confed-api` or the converter, and whenever Cloud is
suspected of having changed. Nothing runs it on a schedule.

## What it covers

The tests are in `crates/confed/tests/live/` and `crates/confed-cloud/tests/live/`. "Someone
else" is the same account acting without confed, and what is on the server is always read
without confed.

- `connection`: `init` stores a token from a flag or the environment and never prints it; each way of
  getting connected wrong has its documented exit code.
- `page_changes`, `labels`, `attachments`: pages, labels and files make the round trip, and someone
  else's renames, moves and deletions meet local edits. Drafts, trashed and archived pages stay out.
- `comments`: a comment is added, replied to, edited, resolved and deleted; an inline comment lands on
  the occurrence asked for; one that somebody else adds is found by a later fetch.
- `converter`: every element the Cloud editor makes, and every kind of link, survives an edit.
- `spaces`, `admin`: a page moved to another space keeps its links, and groups and roles change as
  asked. The site must use space roles for the role test; user commands are left to the organization.
- `scale`: a clone of about 600 pages and 200 attachments gets through the rate limit, each page once,
  and a fetch after one edit reads one page. It runs only with `CONFED_LIVE_CLOUD_SCALE=1`, and keeps
  its space, `CFTSCALE`, for the next run.

## The rules

- **A throwaway site, used by nothing else.** No real content, no real people on it.
- **Nothing about the site reaches the repository**: not its hostname, account ids, page
  ids or tokens — in code, tests, fixtures, docs, commit messages, issues or pull requests.
  Tests read it from the environment. `AGENTS.md` lists what counts and the stand-ins to
  use instead.
- **Test content is invented by the tests.** No page from anywhere real is copied in.
- **Logs stay on your machine.** A `--log` trace or a raw response from a live run is
  never pasted into an issue or committed as it is. A response kept as a test fixture is
  sanitized (ids and names replaced, headers and cookies removed) and gets a README beside
  it saying so.
- **Every space a test makes has a key starting with `CFT`** and a description saying the
  test suite made it. Tests delete their spaces when they end; `make live-sweep` deletes
  any older than a day, except `CFTSCALE`, which the scale test keeps. Never give a real
  space a `CFT` key.

## The site

1. Create a Confluence Cloud site on the free plan at atlassian.com, with an account that
   is used for nothing else: the site admin, which every test runs as. There is no second
   account. "Someone else" — an edit between confed's fetch and push, a comment — is the
   same account acting through the raw-HTTP checker, not through confed.
2. Create a **classic** API token for it at
   id.atlassian.com → Security → API tokens, with an expiry. (Scoped tokens only work through
   `api.atlassian.com`, which confed does not support: `docs/auth.md`.) Write the expiry date down — see
   [Rotating the tokens](#rotating-the-tokens).
3. Note which features the site has on; several tests branch on them:
   - space roles or space permissions: `GET /wiki/api/v2/space-role-mode`
   - folders, whiteboards, databases, live docs (create one of each in a test space to see).

## Running the suite

Set these variables in the shell — never in a file inside the repository. Keeping them in
a private file outside it (`chmod 600`) and sourcing that before a run keeps the token out
of your shell history and of anything you paste:

```bash
export CONFED_LIVE_CLOUD_URL=https://<site>.atlassian.net/wiki
export CONFED_LIVE_CLOUD_USER=<the account's e-mail>
export CONFED_LIVE_CLOUD_TOKEN=<its token>
```

Then:

```bash
make live-sweep        # leftovers of an earlier run first
make test-live-cloud   # every live test, one at a time
make live-sweep        # and again
```

The scale test is slow, so it runs only when asked:

```bash
CONFED_LIVE_CLOUD_SCALE=1 make test-live-cloud
```

It clones `CFTSCALE`, a space of about 600 pages and 200 attachments that the first such run
makes through confed and later runs reuse; the sweep leaves it. It prints the clone's wall
time, its requests by route and how many were answered 429 and retried. Cloud's rate limit
is a budget over time: a quiet site answers no 429, one that has just served two such clones
a dozen. There is no baseline to compare these against, so compare them with the last
run's by hand.

Cloud deletes a space in a background task, after the DELETE has answered, and its v2 space
listing keeps showing a deleted space as `current` for minutes after that; the suite asks
v1 (`rest/api/space/{key}`, 404 once deleted) whether a space is gone.

Without the variables each live test prints `skipped: …` and passes; `make ci` never runs
them. A run prints how many requests its checker made and every `Deprecation`, `Sunset`
or `Warning` header the server sent — check those against
`crates/confed-cloud/README.md`'s table of v1 routes.

A quick check that the variables are right, from any directory:

```bash
CONFED_BASE_URL=$CONFED_LIVE_CLOUD_URL CONFED_USERNAME=$CONFED_LIVE_CLOUD_USER \
CONFED_TOKEN=$CONFED_LIVE_CLOUD_TOKEN confed whoami --json
```

## After a run

- A test that found Cloud behaving differently from `MockClient` is not done until the mock
  behaves the same and an offline test fails without the fix: the live suite finds a bug
  once, and the offline suite keeps it found.
- Record the date of a run that passed in the README's Cloud line, and on the tracking
  issue (#119) — the date and pass/fail only.

## Rotating the tokens

Make new tokens before the old ones expire: create the new token, update the variables
where you keep them (a password manager, not a file in the repository), run
`make test-live-cloud` once, then revoke the old token. An expired token makes every live
test fail with exit 3 ("authentication failed").

## Wiping the site

`make live-sweep` only deletes `CFT*` spaces older than a day. To start clean, delete every
`CFT*` space in Space settings, or wait a day and sweep. Nothing else on the site belongs
to the suite.
