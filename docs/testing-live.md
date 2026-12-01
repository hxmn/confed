# Testing against a live Confluence Cloud site

confed's offline suite tests `confed-cloud` against fixtures and a mock we wrote. The live
suite checks those against Atlassian's real servers. It runs **locally**, by hand — before
a release that touches `confed-cloud`, `confed-api` or the converter, and whenever Cloud is
suspected of having changed. Nothing runs it on a schedule.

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
  any older than a day. Never give a real space a `CFT` key.

## The site

1. Create a Confluence Cloud site on the free plan at atlassian.com, with an account that
   is used for nothing else. This is account **A**, the site admin; most tests run as A.
2. Invite a second account, **B**, as a plain user (product access to Confluence, no admin
   rights). B is the "someone else": edits a page between confed's fetch and push, comments,
   lacks a permission. B needs an e-mail address of its own.
3. For each account, create a **classic** API token at
   id.atlassian.com → Security → API tokens, with an expiry. (Scoped tokens only work through
   `api.atlassian.com` and are a separate question, #112.) Write the expiry date down — see
   [Rotating the tokens](#rotating-the-tokens).
4. Note which features the site has on; several tests branch on them:
   - space roles or space permissions: `GET /wiki/api/v2/space-role-mode`
   - folders, whiteboards, databases, live docs (create one of each in a test space to see).

## Running the suite

Set these variables in the shell — never in a file inside the repository. Keeping them in
a private file outside it (`chmod 600`) and sourcing that before a run keeps the token out
of your shell history and of anything you paste:

```bash
export CONFED_LIVE_CLOUD_URL=https://<site>.atlassian.net/wiki
export CONFED_LIVE_CLOUD_USER=<account A's e-mail>
export CONFED_LIVE_CLOUD_TOKEN=<account A's token>
# for the tests that need someone else:
export CONFED_LIVE_CLOUD_USER_B=<account B's e-mail>
export CONFED_LIVE_CLOUD_TOKEN_B=<account B's token>
```

Then:

```bash
make live-sweep        # leftovers of an earlier run first
make test-live-cloud   # every live test, one at a time
make live-sweep        # and again
```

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
