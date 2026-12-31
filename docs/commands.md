# Command reference

Every flag listed here is one the binary actually accepts today; every example was run
against the mock server the end-to-end tests use. Run `confed <command> --help` for the
same list from the binary itself.

- [Global flags](#global-flags)
- [Output and JSON](#output-and-json)
- [Exit codes](#exit-codes)
- Setting up: [`init`](#confed-init), [`clone`](#confed-clone)
- Syncing: [`fetch`](#confed-fetch), [`pull`](#confed-pull), [`push`](#confed-push)
- Inspecting: [`status`](#confed-status), [`tree`](#confed-tree), [`diff`](#confed-diff),
  [`log`](#confed-log)
- Resolving: [`resolve`](#confed-resolve)
- Authoring: [`new`](#confed-new), [`mv`](#confed-mv), [`rm`](#confed-rm),
  [`attach`](#confed-attach), [`comment`](#confed-comment)
- Finding things: [`search`](#confed-search), [`spaces`](#confed-spaces),
  [`open`](#confed-open)
- Maintenance: [`whoami`](#confed-whoami), [`config`](#confed-config),
  [`doctor`](#confed-doctor), [`export`](#confed-export),
  [`version`](#confed-version), [`commands`](#confed-commands),
  [`completion`](#confed-completion)
- Administration: [`space create`](#confed-space-create), [`admin`](#confed-admin) —
  users, groups, space permissions
- Interactive: [`tui`](#confed-tui)
- Several spaces: [`instance`](#confed-instance) — init, adopt, spaces, clone, create, add,
  remove, status, fetch, pull, push, doctor, mv, locate, tree, search, resume, abort

## Global flags

These work before or after the subcommand: `confed --json status` and
`confed status --json` are the same command.

| Flag | Environment | Meaning |
|---|---|---|
| `--json` | `CONFED_JSON` | Machine-readable output on stdout. Implies `--non-interactive`. |
| `--non-interactive` | `CONFED_NON_INTERACTIVE` | Never prompt; a missing required value exits 2. |
| `--base-url <URL>` | `CONFED_BASE_URL` | Confluence base URL (Cloud includes `/wiki`; Data Center is the context root). |
| `--token <TOKEN>` | `CONFED_TOKEN` | API token (Cloud) or Personal Access Token (Data Center). |
| `--user <NAME>` | `CONFED_USERNAME` | Cloud account e-mail, or a Data Center basic-auth username. |
| `--space <KEY>` | `CONFED_SPACE` | Space key bound to this directory. |
| `--flavor <cloud\|dc\|datacenter>` | `CONFED_FLAVOR` | Skip flavor auto-detection. |
| `--concurrency <N>` | `CONFED_CONCURRENCY` | Maximum concurrent API requests. 0 or unset uses the client's default. |
| `--rate <N>` | `CONFED_RATE` | Requests a second, at most, across everything in flight; 0 for no limit. Default: about five on Cloud, no limit on Data Center. Also the `rate` setting. A 429's `Retry-After` holds back every request, not only the one refused. |
| `-C <DIR>` | — | Run as if confed had been started in `<DIR>`. |
| `-y`, `--yes` | — | Answer yes to confirmations. *Accepted, but nothing prompts for confirmation today; see [known gaps](#known-gaps).* |
| `-v`, `-vv`, `-vvv` | — | More detail on stderr. |
| `-q`, `--quiet` | — | Errors only, and no progress. Conflicts with `-v`. |
| `--silent` | `CONFED_SILENT` | Hide the progress display; everything else is unchanged. |
| `--log <FILTER>` | `CONFED_LOG` | Tracing filter, e.g. `confed_api=debug`. Overrides `-v`/`-q`. |
| `--progress <auto\|jsonl\|none>` | `CONFED_PROGRESS` | How progress is shown; see [Progress](#progress). |
| `--select <PATH>` | — | Print only part of the JSON result; implies `--json`. See [Output and JSON](#output-and-json). |

Resolution order for every parameter is flag → environment → stored config → prompt; see
[auth.md](auth.md#precedence).

Pages are addressed by workspace-relative path, by page id *or* by the page's URL
almost everywhere (`…/spaces/KEY/pages/ID/…`, `…/pages/viewpage.action?pageId=ID`,
`…/display/KEY/Title`), and where a command takes several it also takes globs: `Handbook/**` matches a subtree, `*.md`
matches the top level, and a page or a folder — `Handbook`, `Handbook/` or `Handbook.md` —
selects it and everything under it; `.` selects the current directory. An argument that
selects no page is an error (exit 6) that names it, in `pull`, `push` and `diff`.

## Output and JSON

Human output goes to stdout; log lines, warnings and errors go to stderr. Colour is
enabled only when stdout is a terminal and `NO_COLOR` is unset.

With `--json`, stdout carries exactly one envelope, success or failure:

```json
{
  "confed": {
    "schema": 2,
    "version": "0.1.0",
    "command": "status",
    "ok": true,
    "exit_code": 0,
    "duration_ms": 12
  },
  "result": { "space": "DOCS", "clean": true, "pages": [] },
  "errors": [],
  "warnings": []
}
```

`confed.schema` is bumped only for a breaking change. Adding a field to a `result` is
additive and does not bump it, so parse defensively and ignore what you do not know.
`errors[]` entries carry `code` (the exit code's name), `message`, and often `hint`.
`ok` is true for exit codes 0 and 10.

The schemas live in [`reference/json/`](reference/json/) — `envelope.schema.json` plus one
per command — and the end-to-end tests validate real output against them.

`--select PATH` prints only part of the envelope instead of all of it, for scripts and
agents that would otherwise pipe it through `jq`, `grep` or a script:

| In a path | Means |
|---|---|
| `a.b` | Keys into `result` — or into the envelope, when the path starts with `confed`, `result`, `errors` or `warnings`. |
| `0` | An index into an array. |
| `*` | Every element of an array, or every entry of an object, with the rest of the path applied to each. An array stays an array; an object keeps its keys. |
| `[field=value]` | The same, for the elements that match only. `field` is a dot path into each element, `!=` keeps those that differ, several filters all have to hold, and a list matches by any of its elements. The value is compared as text; quote it (`[name="Alice Ng"]`) when it has a `]` in it. |
| `a,b` | Several paths: an object keyed by path. |

What is not there is `null`. A path that cannot be read (an unclosed `[`) is exit 2,
before the command runs. The exit code is otherwise the command's own.

**Quote the path.** `*` and `[` are the shell's too, and zsh refuses an unquoted
`spaces.*.result.clean` with "no matches found" before confed starts.

```bash
confed instance status --summary --select 'spaces.*.result.clean'     # [true, true]
confed instance status --select 'spaces[ok=false].space_key'          # the spaces that failed
confed admin perms list DOCS: --select 'permissions[subject.name=tech-writers].operation'
confed instance mv … --dry-run --select 'summary,blocking,renamed'
```

stdout may be closed early (`confed status --json | head`): confed stops writing
quietly rather than failing.

## Exit codes

| Code | Name | Meaning |
|---|---|---|
| 0 | `OK` | Success, including "nothing to do". |
| 1 | `ERROR` | Unexpected or internal failure: I/O, SQLite, a conversion bug. Also `doctor` with a failing check. |
| 2 | `USAGE` | Bad arguments, or a required value that could not be resolved without prompting. |
| 3 | `AUTH` | The server rejected the credentials (401), or a sign-in page answered instead of the API. |
| 4 | `CONFLICT` | A version conflict, or an unresolved merge conflict. |
| 5 | `NETWORK` | Connectivity, TLS, timeout, or rate limiting that survived the retries. |
| 6 | `NOT_FOUND` | No such page, space, attachment, or comment. |
| 7 | `STATE` | A local precondition failed: not a workspace, local edits would be clobbered, tool-managed frontmatter was edited, the lock is held, `.session.db` is too permissive. Also a refusal as things stand on the server: a space key that is taken, and any permission the server refused (403, `kind` `no_permission`): a restricted page, a missing space permission. |
| 8 | `PARTIAL` | Some operations succeeded and some failed; the details are in `result`. |
| 9 | `UNSUPPORTED` | The operation does not exist on this Confluence flavor or release: a Data Center older than an `admin` command needs, creating a user on Cloud, `--role` on a site without space roles. |
| 10 | `DIFFERENCES` | Differences exist. Only ever produced by `--exit-code`, and deliberately outside the error range. |
| 130 | `INTERRUPTED` | Stopped by Ctrl-C. `fetch`, `pull`, `push`, `clone`, the `instance` fetch, pull, push and clone, and commands with `--push` stop between pages: the first Ctrl-C lets the page in hand finish and be recorded, the result lists what was done and says `"interrupted": true`, and a second Ctrl-C quits at once. Every other command quits on the first. Run the command again to carry on. |

Two behaviours are worth knowing because they are not obvious from the table:

- **`status` and `pull` exit 4 whenever a page is conflicted**, with or without
  `--exit-code` — `pull` for every page in its scope still conflicted, not only the ones
  it just merged (those left from before are listed in `result.conflicted` with `"ops":
  ["unresolved"]`). A conflict is not a difference to be reported, it is a state that
  blocks pushing.
- **A refused permission is 7, not 3.** 3 means the credential itself was rejected and
  `confed init` would fix it; `no_permission` from `space create` means it was accepted
  and lacks a permission, which a new token would not change.
- **`resolve` exits 7, not 4, when markers remain.** The file is a local state problem at
  that point: you were asked to edit it and it still has markers in it.

[troubleshooting.md](troubleshooting.md) has one section per code with symptoms and fixes.

---

## confed init

Authenticate, bind the directory to a space, and create local state. Verifies the
credential with a `whoami` call before writing anything, so a failure leaves no
half-built workspace behind.

| Flag | Meaning |
|---|---|
| `--credential-store <keyring\|sqlite>` | Force where the token is stored instead of preferring the keyring. |
| `--no-agent-docs` | Do not generate `CLAUDE.md` and `AGENTS.md`. |
| `--force` | Re-bind a directory that is already bound to a different space. |

Creates `.state.db` and `.session.db`, extends `.gitignore` with `.state.db`,
`.session.db` and `.confed.lock`, and writes the two agent contract files.

```bash
# Human, Cloud: prompts for the token with hidden input.
confed init --base-url https://acme.atlassian.net/wiki --user you@example.com --space DOCS

# Agent or CI: nothing prompts, everything is checked from the envelope.
CONFED_TOKEN=$TOKEN confed init --json \
  --base-url https://wiki.corp.example.com/confluence --space DOCS \
  --credential-store sqlite

# Point an existing workspace at a different space, deliberately.
confed init --space RUNBOOKS --force
```

## confed clone

`init` plus a first `pull`, into a new directory — for one space, or with `--all` for every
space you can see.

```
confed clone <SOURCE> [DIRECTORY] [--from <WORKSPACE>] [init flags]
confed clone --all [ROOT] [--from <WORKSPACE>] [--pull] [--type global|personal]
             [--include <KEY>]... [--exclude <KEY>]... [init flags]
```

`SOURCE` is a space key or a space URL. A URL supplies both the base URL and the key, and
both Cloud (`/wiki/spaces/DOCS/...`) and Data Center (`/display/DOCS/...`, with or without
a context path) are understood. `DIRECTORY` defaults to the space key and must not already
exist with content in it.

| Flag | Meaning |
|---|---|
| `--from <WORKSPACE>` | Take the base URL, flavor, user and token from an existing workspace. |
| `--all` | Clone every space, each into `ROOT/<KEY>`. `ROOT` defaults to the current folder. |
| `--pull` | With `--all`: pull the spaces already cloned instead of skipping them. |
| `--root <PAGE>` | Sync only this page and the pages below it — an id, URL or title. Stored as `scope_root`, so later fetches and pulls keep to it; pages outside are never written. |
| `--label <LABEL>` | Sync only pages carrying this label (with `--root`, the subtree's pages that carry it). Stored as `scope_label`. A page that later leaves the scope — moved out of the subtree, its label taken off — leaves the workspace as a removed page does: its file goes when clean, and it is named and kept when it has local edits. |
| `--type <global\|personal>` | With `--all`: which spaces to take. Default `global`, which is every space that is not personal. |
| `--include <KEY>` | With `--all`: take only the spaces named, of either type. Repeatable. |
| `--exclude <KEY>` | With `--all`: leave this space out. Repeatable; wins over `--include`. |

Plus `init`'s `--credential-store`, `--no-agent-docs` and `--force`.

```bash
confed clone https://acme.atlassian.net/wiki/spaces/DOCS --user you@example.com
confed clone DOCS ./docs --base-url https://wiki.corp.example.com/confluence
confed clone DOCS --json | jq '.result.pull.created | length'
```

### Reusing another workspace's credential

`--from` reads the source workspace's `.state.db` and `.session.db`, and its keyring entry
when the token is kept there, so a second space on the same instance needs nothing typed:

```bash
confed clone ENG --from ../DOCS
```

The borrowed values stand where a workspace's own stored settings would: `--token`,
`--user` and `--base-url`, or their `CONFED_*` variables, still win. A `--base-url`, space
URL or `--flavor` that does not match the source is refused with exit 2 rather than
sending its token to another host. The credential is checked with `whoami` before anything
is written (exit 3 if it has been revoked), and is stored the way the source stores it
unless `--credential-store` says otherwise. [auth.md](auth.md#reusing-a-credential-across-workspaces)
covers the keyring case.

Without `--from`, at a terminal, when the folder the new workspace goes into holds exactly
one workspace (for the same base URL, when one was given), `clone` offers to use its
credential. It never takes it without asking.

### Cloning every space

`--all` verifies the credential once, lists spaces with the same call `confed spaces`
uses — every page of them, with no 50-space cap — and clones them one after another, each
with its own `--concurrency`.

```bash
confed clone --all ~/wiki --from ~/wiki/DOCS
confed clone --all --from DOCS --exclude ARCHIVE --pull
confed clone --all --from DOCS --json | jq -r '.result.spaces[] | "\(.status)\t\(.key)"'
```

For each space:

- **cloned** — the folder did not exist, or was empty: `init` and a first `pull`.
- **skipped** — the folder is already a workspace for that space, and is left as it is.
- **pulled** — the same, with `--pull`: it is pulled instead.
- **failed** — anything else, recorded with its reason, and the run moves on: a folder in
  the way, a workspace for another space or instance, an `--include` key the server does
  not list, a pull that left conflicts.

It ends with a summary line per space. `--json` puts the same in `result.spaces[]`, with
`key`, `dir`, `status`, `pages` and `error` ([schema](reference/json/clone.schema.json)).
Any failed space makes the exit code 8. Interrupting the run leaves every space that
finished untouched; run the same command with `--pull` to resume, which also completes a
space whose first pull was cut short. `rules_page_id` is left unset in each new workspace.

## confed fetch

Download remote state into `.state.db`. Working files are never touched, so this is the
safe way to find out what changed. Interrupted fetches resume rather than restart.

| Flag | Meaning |
|---|---|
| `--page <PAGE>` | Restrict to these pages (path or id), and read their attachments and comments again. Repeatable. |
| `--since <RFC3339>` | Only pages modified at or after this timestamp. |

A comment added or edited in Confluence does not change its page's version, so `fetch`
also asks the server which pages were commented on since its last check and reads those
pages' comments again: `result.comments_refreshed` counts them, `result.comments_changed`
lists the ones that had changed. `--page` reads the named pages' comments regardless,
which is also what sees a deleted comment. `--since` skips the check. See
[sync.md](sync.md#comments-change-without-their-page).

Attachments are looked for the same way, for the same reason — attaching a file to a
page, or uploading one into a comment on it, changes no page version:
`result.attachments_refreshed` counts the unchanged pages whose attachments were listed
again and `result.attachments_changed` lists the ones where the list had changed. `fetch`
only records that; the files are downloaded, and the copies of deleted ones removed, by
`pull`. See [sync.md](sync.md#attachments-change-without-their-page).

Exits 8 if some pages failed after retries, or the attachments or comments of some could
not be read; the failures are listed in `result.failed` and repeated as warnings. A search
that fails is a warning (`result.attachment_check_failed`, `result.comment_check_failed`),
not a failure.

A page missing from the listing is asked for by itself, and marked deleted only when the
server says it is gone. If that would mark at least five pages and more than half of the
space deleted, the fetch stops with exit 7 (`kind` `mass_delete`) and marks nothing: a
wrong server behind the URL, a permission change or an outage is far likelier than an
emptied space. `--allow-mass-delete` (on `fetch` and `pull`) lets it through.

```bash
confed fetch
confed fetch --since 2026-08-01T00:00:00Z --json
confed fetch --json | jq '{fetched: .result.fetched, unchanged: .result.unchanged}'
```

## confed pull

Fetch, then materialize pages, attachments and comment sidecars into files.

| Flag | Meaning |
|---|---|
| *(positional)* | Paths or globs to pull. Default is the whole space. |
| `--page <ID>` | Restrict to these page ids. Repeatable. |
| `--label <LABEL>` | Only pages carrying this label (resolved on the server with CQL). |
| `--cql <QUERY>` | Restrict with an arbitrary CQL query. |
| `--no-fetch` | Use the state already in `.state.db`. |
| `--force` | Overwrite local changes instead of stopping. |
| `--reset` | Make every tracked page match the server again, discarding local edits, merges, conflicts, comment drafts and modified attachments. Files that exist only locally are left alone. Preview it with `--reset --dry-run`. |
| `--no-merge` | Do not three-way merge diverged pages; stop instead. |
| `--dry-run` | Report what would be written without writing it. |
| `--no-attachments` | Skip downloading attachments. |
| `--no-comments` | Skip writing comment sidecars. |
| `--allow-mass-delete` | Mark pages deleted, and remove their files, even when the server says most of the space is gone (see `fetch`). |

Safety rule: `pull` never overwrites local work it cannot merge. A page in scope that
would lose it is left as it is, and everything else is pulled; the command exits 7 and
lists each such page in `result.skipped_dirty` (`path`, `page_id`, `reason`) and in the
warnings, with the way out — for a page removed on the server, `pull --force <path>` or
keeping the text as a new page. A page whose file you deleted and whose page is gone on
the server too is simply forgotten. Diverged pages are merged by default; a merge that
leaves markers exits 4.

Comments are pulled even when their page did not change: a page whose comments were
added or edited on the server is listed in `result.updated` with `"ops": ["comments"]`.
Naming pages (paths, `--page`, `--label`, `--cql`), `--force` and `--reset` read the
comments of every page in scope directly, which is what also picks up a comment deleted
on the server. See [sync.md](sync.md#comments-change-without-their-page).

Attachments are pulled the same way. A page that had a file attached or replaced on the
server — on the page, or through a comment — is listed in `result.updated` with `"ops":
["attachments"]` (or `["attachments", "comments"]`): the file is downloaded into the
sidecar and `confed.attachments` in the page's frontmatter is rewritten, while the page's
text and version stay as they were. `result.attachments_downloaded` counts the files
written. An attachment **deleted** on the server is found when the page is named, or
under `--force` or `--reset`: its entry leaves the frontmatter, its copy leaves the
sidecar, and `result.attachments_removed` counts it. A file you changed locally is never
overwritten or removed by a plain pull — it is kept, with a warning saying what the
server has. A file that fails to download is a warning too, and the next pull asks for it
again. See [sync.md](sync.md#attachments-change-without-their-page).

```bash
confed pull                                  # the whole space
confed pull "Team Handbook/**"               # one subtree
confed pull --cql 'label = "runbook"' --dry-run
confed pull --json | jq '.result | {created: (.created|length), merged: (.merged|length), conflicted: (.conflicted|length)}'
```

## confed push

Upload local changes: bodies, titles, labels, parents, new pages, deletions, attachments,
and comment drafts.

| Flag | Meaning |
|---|---|
| *(positional)* | Paths or globs to push. Default is everything with local changes. |
| `--dry-run`, `--preview` | Show exactly what would be sent, without sending it — and, under `losses`, each edited block whose base holds what Markdown cannot spell (a coloured span, column widths), which regenerating it drops. |
| `--interactive` | Confirm each page before uploading. Requires a terminal; exits 2 without one. |
| `-m`, `--message <TEXT>` | Version comment recorded on the server. |
| `--allow-delete` | Actually delete pages and attachments on the server that were deleted locally. |
| `--allow-empty` | Upload an empty file over an attachment that has content. Held back otherwise, with a reason under `skipped`: it is almost never meant. |
| `--no-attachments` | Do not upload attachments. |
| `--no-comments` | Do not post comment drafts. |

`push` refuses, rather than forces, three situations, listing them under `result.skipped`:
an unresolved conflict, hand-edited tool-managed frontmatter, and a base version older
than the last fetched remote version. The first and third make the command exit 4; a
local deletion without `--allow-delete` is merely skipped and the command still exits 0.
A page the server rejects lands in `result.failed` and the command exits 8.

Attachment work is reported too, and `--dry-run` reports exactly what the real push
would do: `result.attachments_uploaded` and `result.attachments_deleted` hold
workspace-relative paths of the files (`Team Handbook/.Onboarding/plan.pdf`), and an attachment gone locally without `--allow-delete` joins
`result.skipped` rather than being dropped quietly.

A `parent_id:` that names a page in another space is a move between spaces, which a push
does not make. The page is refused: it is in `result.skipped` and `result.cross_space`,
with an `errors` entry, and the command exits 7. The hint names `confed instance mv`.
Other pages push as usual.

confed's own partial downloads (`*.confed-part`, left by a `pull` that died
mid-stream) are never push candidates and never appear in a plan. The next `pull` of
the page sweeps them out of the sidecar.

```bash
confed push --dry-run                                    # always look first
confed push "Runbooks/**" -m "quarterly review"
confed push --interactive                                # confirm page by page
confed push --dry-run --json | jq -r '.result.pushed[] | "\(.path) v\(.from_version)->\(.to_version) [\(.ops|join(","))]"'
```

## confed status

A git-style summary, computed from local state only.

| Flag | Meaning |
|---|---|
| `--fetch` | Refresh remote state from the server first. |
| `--short` | One line per changed page: a status letter and the path. |
| `--exit-code` | Exit 10 when anything differs. |
| `--summary` | Counts instead of every page: `counts_by_state`, `pages_total`, and `changed`, the first 20 pages that differ. |

Status letters, in the spirit of `git status --short`: `M` modified, `B` behind, `V`
diverged, `A` new locally, `R` new on the server, `D` deleted locally, `X` deleted on the
server, `C` conflicted, `?` untracked.

```bash
confed status
confed status --short
confed status --fetch --json | jq -r '.result.pages[] | select(.state=="diverged") | .path'
```

Two comment counts ride along with each page: `comment_drafts` (body `new` marks plus
sidecar `confed:new` entries, posted by the next push) and `orphaned_comments` (open
inline comments whose text is gone). Both are omitted from the JSON when zero, and the
human output lists pages with drafts under *Comment drafts* — with `c` as the short
code when the page is otherwise unchanged.

`attachments_pending` counts the files in a page's sidecar that the next push would
upload, replace with a new version or delete on the server (omitted when zero). A page
with any is not clean — `M` in `--short`, listed under *Attachments to push*, and
`--exit-code` returns 10 — even when its Markdown is unchanged. `--summary` gives the
total.

## confed tree

```bash
confed tree                                   # the whole space
confed tree "Team Handbook.md" --depth 1      # a page's children
confed tree 1001 --remote --json              # as the server lists it now
```

The space's pages as the server nests them, in sibling order, each with its id and
title, and its path when it has been pulled. Only pages: other files in the workspace
never show. From the last fetch, or, with `--remote`, the server now. `--json`:
[`tree.schema.json`](reference/json/tree.schema.json).

## confed diff

Compare snapshots. By default it is base against your working file — what `push` would
change — and it needs no network at all.

| Flag | Meaning |
|---|---|
| *(positional)* | Paths or globs to diff. |
| `--remote` | Fetch, then compare local files against the remote state. |
| `--conf-format` | Diff the Confluence markup that `push` would upload, not the Markdown. `--storage` is accepted as an alias. |
| `--stat` | Summarize with per-page insertion and deletion counts. |
| `--name-only` | List changed paths only. |
| `--exit-code` | Exit 10 when there are differences. |
| `--base` | Also show what the *server* changed since the same base, so both sides of a divergence are visible together. |
| `--version <N>` | Compare the file with version N of the page on the server instead of its base (one page; `change` is `differs_from_version`). |

```bash
confed diff "Team Handbook/Onboarding.md"
confed diff --remote --name-only --exit-code     # scriptable "has the server moved?"
confed diff --json | jq -r '.result.pages[] | "\(.path) +\(.additions) -\(.deletions)"'
```

## confed resolve

Finish a merge and clear the conflicted state.

| Flag | Meaning |
|---|---|
| *(positional)* | Pages to mark resolved. Default is every conflicted page. |
| `--ours` | Keep the local side of every conflict block and drop the markers. |
| `--theirs` | Keep the remote side instead. |
| `--list` | List unresolved conflicts and change nothing. |

Without `--ours`/`--theirs`, confed checks that you removed the markers yourself. If any
remain, nothing is cleared and the command exits 7 naming the line numbers.

```bash
confed resolve --list
confed resolve "Team Handbook/Onboarding.md"
confed resolve --theirs "Drafts/Scratch.md" --json | jq '.result.resolved'
```

## confed new

Scaffold a page file with writable frontmatter and no `confed:` block, so the next `push`
creates it on the server. The parent is inferred from the directory. A file at the top of
the workspace becomes a page at the top of the space, beside the home page — on Cloud too,
which would otherwise put a page created without a parent under the home page.

| Flag | Meaning |
|---|---|
| `--title <TEXT>` | Page title. Defaults to the filename. |
| `--label <LABEL>` | Label to apply. Repeatable. |
| `--template <FILE>` | Start from this Markdown file. |
| `--push` | Create it on the server immediately. |

```bash
confed new "Runbooks/Database Failover" --label runbook
confed new "Notes/2026-08-16" --push --json | jq -r '.result.push.created[0].page_id'
```

## confed mv

Rename, move, or reorder a page. The change is applied on the server by the next `push`
unless `--push` is given.

| Flag | Meaning |
|---|---|
| *(positional)* | `<SOURCE> [DESTINATION]` — source is a path or id. |
| `--before <SIBLING>` | Place before this sibling. |
| `--after <SIBLING>` | Place after this sibling. |
| `--position <N>` | Absolute position among siblings. |
| `--rename-title` | Also change the page title to match the new filename. |
| `--push` | Apply on the server immediately. |

```bash
confed mv "Drafts/Plan.md" "Roadmap/2026 Plan.md" --rename-title
confed mv "Roadmap/2026 Plan.md" --after "Roadmap/2025 Plan.md" --push
```

`--before`, `--after` and `--position` change the order on the server, which `push`
does not carry, so they need `--push` (exit 2 without it). `result.reordered` says
whether the server was asked. On Data Center, which has no REST route for it, this
goes through the web UI's move action, as for `confed instance mv`. Data Center does
not report the order of pages back, so confed can't read the result back: check it in
the browser.

`confed mv` moves within one space. In an [instance root](#confed-instance), a destination
inside another space's workspace (`../ENG/Runbooks/Plan.md`, or `ENG:Runbooks/Plan.md`)
is exit 2. The error prints the `confed instance mv` command that makes the move.

## confed rm

Delete a page locally and record the deletion. The server is not touched until
`confed push --allow-delete`, or immediately with `--push`.

| Flag | Meaning |
|---|---|
| `--keep-local` | Record the deletion but keep the file on disk. |
| `--push` | Delete on the server immediately — only the pages named; nothing else is pushed. Asks first, before anything is removed; unattended (`--json`, no terminal) it needs `--yes`, or exits 2 and changes nothing. |
| `--dry-run` | Say what would be removed (and, with `--push`, deleted on the server) and change nothing. |

`--json` reports each page under `removed` with `server_deleted`, true when the push
deleted it.

```bash
confed rm "Drafts/Obsolete.md" --push --dry-run
confed rm "Drafts/Obsolete.md"
confed push --allow-delete
confed rm 163842 --push --yes --json
```

After a page is gone from the workspace its id still works where the server or the
history can answer: `confed log <id>`, `confed log --local <id>`, and `confed comment
list <id>` (read from the server, with a warning saying so).

## confed attach

Manage a page's attachments. Files are copied into the page's sidecar directory and
uploaded by the next `push`.

| Flag | Meaning |
|---|---|
| *(positional)* | `<PAGE> [FILES...]` |
| `--list` | List the page's attachments as of the last fetch or pull. |
| `--remote` | With `--list`, ask the server instead of the local state. |
| `--rm <FILENAME>` | Remove an attachment by filename. |
| `--push` | Upload immediately; with `--rm`, delete on the server immediately. |

`--list` reads the local state, so it is only as fresh as the last `fetch`; the JSON
says which it is in `result.source` (`cache` or `server`). Each local entry says whether
the file is in the sidecar (`downloaded`); one that is not arrives with the next `confed
pull`. A plain `pull` brings in files added to any page, and `confed pull <page>` also
notices one deleted from that page.

`--rm` always removes the local file, and reports what happened on the server rather
than assuming. With `--push` it deletes the attachment there and then, and
`result.removed_on_server` is `true`. Without it the deletion is staged:
`result.staged` is `true`, and the next `confed push --allow-delete` applies it.
Removing a name that is neither in the sidecar nor on the page is exit 6, not a
silent success. `--rm --push` cannot delete the page itself, whatever else is
staged for it — only the attachment. An attachment the server has in a version that
was never pulled here is refused with exit 7: `confed pull` the page first, so that
what is deleted is a file this workspace has seen.

```bash
confed attach "Team Handbook/Onboarding.md" ./diagram.png
confed attach "Team Handbook/Onboarding.md" --list --remote --json | jq -r '.result.attachments[].file'
confed attach 163842 --rm old-diagram.png --push
```

## confed comment

Read and write page comments. The sidecar file `.<page>/comments.md` is the primary
store; these subcommands are structured accessors over it, and `--push` syncs
immediately.

| Subcommand | Flags |
|---|---|
| `comment list <PAGE>` | `--unresolved`, `--inline`, `--refresh` (read the page's comments from the server first) |
| `comment add <PAGE>` | `-m`, `--body <TEXT>`, `--anchor <TEXT>`, `--occurrence <N>`, `--sidecar`, `--push` |
| `comment reply <COMMENT_ID>...` | `-m`, `--body <TEXT>` (required), `--push` |
| `comment resolve <COMMENT_ID>...` | `--all <PAGE>`, `--push` (on Data Center, inline threads only) |
| `comment edit <COMMENT_ID>` | `-m`, `--body <TEXT>` (required); applied on the server at once |
| `comment rm <COMMENT_ID>...` | global `--yes` to skip the question; deletes on the server at once, replies included |
| `comment prune-markers <page>` | `--dry-run`, `-m`; removes the `orphan_markers` from the page, keeping their text, as one new version (pull first if the server has a newer one) |

`list --json` gives each comment `resolved` and `thread_resolved` (a reply carries its
thread's status) and the page's `orphan_markers`: inline markers no comment claims.
`list` reads the local copy: `checked_at` is when confed last asked the server about
comment changes (null if it never has), and an edit made in Confluence since then is not
in it. `list --refresh` reads the page's comments from the server first, updates
`comments.md` and the marks in the page to match, and reports `refreshed: true` and
whether anything had `changed`.
A push reports `comments_added`, `replies_added` and `comments_resolved` separately;
`reply --push` lists each reply with the `parent` it was posted under — an inline thread
is one level deep, so a reply to a reply there goes to the thread's root.

On Data Center inline comments go through the server's undocumented inline-comment API;
page comments cannot be resolved there (exit 9; `resolve --all` lists them as skipped).

`--anchor` falls back to a `comments.md` draft when the text cannot carry a body mark
(inside a ```` ```confluence ```` block, read differently in the Markdown, or a
multi-line comment); `--json` says `"written_to": "sidecar"` and why.

Comment bodies are converted in the page's context: `[@Name](user:<userkey>)` (or
`user:account-id=…` on Cloud) is a mention, `[Title](Other.md)` a page link. `confed
user search <name> --json` gives each person's `userkey`, `account_id` and the mention to
paste.

Page arguments everywhere are relative to the current directory, like git's, then the
workspace root; a miss names where it looked and suggests the closest page.

`--anchor` writes the draft into the page body as a `<!--c new …-->` mark around the
text (see [format.md](format.md#inline-comments-in-the-page-body)). Text that appears
more than once is an error listing the occurrences with their lines; `--occurrence N`
picks one. `--sidecar` writes a `confed:new anchor="…"` entry into the sidecar instead,
which requires the text to be unique. `comment list --json` reports, for each inline
comment, whether it is `placed` in the body and on which `line`.

```bash
confed comment list "Team Handbook/Onboarding.md" --unresolved
confed comment add 163842 -m "Reviewed for Q3." --push
confed comment list 163842 --json | jq -r '.result.comments[] | "\(.author): \(.body_markdown)"'
```

## confed log

Version history for one page, or — with no page — recent activity across the space this
directory is bound to, most recently changed first.

| Flag | Meaning |
|---|---|
| `--limit <N>` | How many versions, or pages, to show. Default 20. |
| `--local` | Show confed's own sync log instead of the server's history. |
| `--show <N>` | With a page: print version N of it as Markdown, rendered as its file is. |

For one page the human output marks the version your local file is based on with `*`.
For the space it prints when, version, author, title and — for pages you have pulled —
the file to edit. The server does the ordering, so a space log is one request whatever
the space's size. `--local` never touches the network or your credential store.

```bash
confed log                                   # what changed in the space lately
confed log --limit 5 --json | jq -r '.result.pages[] | "\(.when) \(.title)"'
confed log --local                           # every sync confed has made here
confed log "Team Handbook/Onboarding.md"
confed log 163842 --limit 5 --json | jq -r '.result.versions[] | "v\(.number) \(.author)"'
confed log 163842 --local --json | jq -r '.result.entries[] | "\(.ts) \(.op) \(.result)"'
confed log "Team Handbook/Onboarding.md" --show 4    # what version 4 said
```

## confed restore

Write an old version of a page into its file — its text and its title — as a local
change. Nothing is rewritten on the server: `status` shows the page `modified`, `diff`
shows what goes back, and `push` sends it as a new version. The file stays based on the
version it was, so a page edited on the server meanwhile merges like any other edit.

| Flag | Meaning |
|---|---|
| *(positional)* | The page (path or id). |
| `--version <N>` | The version to bring back; `confed log <page>` lists them. |
| `--push` | Push it right away, with the version comment "Restore version N". |

```bash
confed log "Team Handbook/Onboarding.md"
confed diff "Team Handbook/Onboarding.md" --version 4
confed restore "Team Handbook/Onboarding.md" --version 4
confed restore 163842 --version 4 --push --json
```

## confed search

Search the server. Plain words are wrapped into a CQL text query scoped to the bound
space; anything containing a CQL operator is passed through untouched. Results that exist
locally are annotated with their path.

| Flag | Meaning |
|---|---|
| `--limit <N>` | Maximum results. Default 25. |
| `--all-spaces` | Search every space, not just the bound one. |

```bash
confed search "database failover"
confed search 'label = "runbook" and lastmodified > now("-7d")'
confed search "vpn" --json | jq -r '.result.results[] | "\(.title)\t\(.local_path // .url)"'
```

## confed spaces

List the spaces visible to your credentials. `--limit <N>` defaults to 50. Useful before
`init` when you do not know the key. To clone them all, use
[`confed clone --all`](#cloning-every-space).

```bash
confed spaces
confed spaces --limit 200 --json | jq -r '.result.spaces[] | "\(.key)\t\(.name)"'
```

## confed space create

```bash
confed space create NOTES --name "Team Notes" --description "…" --dry-run --json
confed space create NOTES --name "Team Notes" --private
```

Creates a space, which the server gives a home page, and nothing else: no workspace is
made (`confed clone NOTES` makes one; from an instance root,
[`confed instance create`](#confed-instance-create) does both). `--name` is asked for on
a terminal and required otherwise; `--description` is plain text; `--private` makes a
space only you can see (Data Center `rest/api/space/_private`, Cloud
`createPrivateSpace`). On a terminal it asks first, unless `--yes`.

The key must be uppercase letters A-Z and digits, 1 to 255 characters, on both flavors.
Before anything is created confed asks whether a space has the key, archived and
personal spaces included. `--dry-run` also asks whether you may create spaces, and
changes nothing. Cloud says so in `user/current?expand=operations`; Data Center has no API
for it, so confed sends a create with the key `!`, which no server accepts, and
reads whether it was refused for the permission (403) or for the key (400).

The result is `space` (`key`, `id`, `name`, `home_page_id`, `url`); a dry run has
`space`, `checks` (`key_free`, `taken_by`, `may_create`) and `planned`. A refusal is in
`errors` with a `kind`, beside its `code`:

| `kind` | Exit | |
|---|---|---|
| `invalid_key` | 2 | not uppercase letters and digits, or longer than 255; the message says what is allowed |
| `name_required` | 2 | `--name` missing without a terminal |
| `key_taken` | 7 | a space has the key: current, archived, or a personal `~user` space |
| `no_permission` | 7 | the account lacks the global "Create Space" permission (Cloud: the site's) |

A dry run lists every problem it finds, with the plan, and exits with the first one's
code. `docs/reference/json/space.schema.json` describes the result.

## confed admin

Administer the instance: users, groups, and who may do what in a space. It needs an
administrator's credential (on Data Center the Confluence Administrator permission, on
Cloud a site admin; space permissions need the space's admin permission) and no
workspace — a base URL and a token are enough, from flags, the environment, or the
workspace or instance root you run it in. At an instance root the credential is the
instance's, found as `confed instance` finds it: the root's shared one, else the first
workspace's own.

```bash
confed admin group create tech-writers
confed admin group add tech-writers alice.ng bob.lee
confed admin group create notes-team --members-from tech-writers   # a copy of a group
confed admin perms copy --from DOCS --to NOTES \
  --subject group:tech-writers --as group:notes-team             # what one holds, to another
confed admin perms grant group:tech-writers --op space:read,page:create,comment:create
confed admin perms list --space DOCS
confed admin perms list DOCS:                       # the same
confed admin user create carol --full-name "Carol Diaz" --email carol@example.com --notify
```

| Command | Does |
|---|---|
| `user create <USERNAME> --full-name N --email E` | Create a user. The password comes from stdin with `--password-stdin`, from a hidden prompt on a terminal, or not at all with `--notify` (the user is mailed a link to set one). Without a terminal and without either flag: exit 2. |
| `user update <USERNAME> [--full-name N] [--email E]` | Change a user's profile. |
| `user disable` / `user enable <USERNAME>` | Stop a user signing in, or let them again. Their content stays. |
| `user delete <USERNAME>` | Delete a user, following the server's background task. Asks first. |
| `user groups <USER>` | The groups a user is in. |
| `group list [--match TEXT] [--limit N]`, `group members <NAME>` | Every group, or those whose name contains TEXT in any letter case; who is in one. |
| `group create <NAME> [--members-from GROUP]`, `group delete <NAME>` | Create a group, empty or with everybody who is in another; delete one (deleting asks first; its members stay). |
| `group add <NAME> [<USER>…] [--members-from GROUP]` / `group remove <NAME> <USER>…` | Change who is in a group, one user at a time: those that fail are listed in `errors` and make the exit 8, and the rest are still changed. |
| `perms list [KEY:] [--subject S] [--compact]` | Every permission granted in the space and, on a Cloud site with roles, every role assigned. `--subject` keeps one subject's; `--compact` gives one entry per subject. |
| `perms roles [KEY:]` | The roles a Cloud space can assign. |
| `perms grant <SUBJECT> [KEY:] --op T:K…` | Grant operations, leaving the subject's others alone. |
| `perms grant <SUBJECT> [KEY:] --role R` | Assign a role, by name or id (Cloud sites with roles). A role the space does not have is exit 6, `kind` `unknown_role`, naming the roles it has. |
| `perms revoke <SUBJECT> [KEY:] --op T:K…` / `--role` | Revoke operations, or take the subject's role away. Asks first. |
| `perms copy --from KEY --to KEY [--subject S [--as S2]]` | Grant in one space what subjects hold in another: every subject's, or one's, to itself or to another subject. |

- **People and groups.** A user is a username on Data Center and an account id on Cloud
  — `confed user search` prints both. A `perms` subject is `group:NAME`, `user:NAME` or
  `anonymous`.
- **A change says what it came to**, read back from the server, so nothing has to be
  listed afterwards to check it. `perms grant` and `revoke` give `held`: every operation
  the subject holds in the space now (`operations` is what was asked for). `group add`
  and `remove` give `members`, everybody in the group now; `users`, those added or
  removed; `already_members` (or `not_members`), those for whom there was nothing to
  do; and `unknown_users`, those the server knows nobody by — each also an entry in
  `errors` with `kind` `unknown_user`. With several users named, an unknown one stops
  none of the others (exit 8); named alone, it is the command's failure (exit 6).
- **Copying a group.** `group create NEW --members-from OLD` reads who is in OLD, creates
  NEW and adds them, and reports it as `group add` does (`users`, `members`, `errors`),
  with `members_from`. A source that does not exist is exit 6 before NEW is made, and a
  NEW that exists already is exit 4, `kind` `group_exists`: `group add NEW
  --members-from OLD` adds to it, and is safe to run again. `--dry-run` reads OLD and
  lists who would be added.
- **Copying permissions.** `perms copy --from SRC --to DST` grants in DST what each
  subject holds in SRC — every permission, and on a Cloud site with roles its role.
  `--subject S` copies one subject's, and `--as S2` grants them to S2 instead (S2 has to
  exist: exit 6, `kind` `unknown_group` or `unknown_user`, before anything is sent;
  within one space, `--as` copies from one subject to another). Nothing is revoked: what
  DST grants already stays. `copied` has one entry per subject — `from`, `subject` (who
  got them), `granted`, `already_granted`, and `held`, everything the subject holds in
  DST afterwards — so running it again grants nothing and says so. A subject that fails
  has `"ok": false` and an entry in `errors`, the others are still copied, and the exit
  is 8. What nothing can be granted to (a user the server no longer knows, Cloud's
  access classes) is listed in `skipped` with the reason. A `--subject` that holds
  nothing in SRC is exit 6, `kind` `nothing_to_copy`. `--dry-run` reads both spaces and
  reports the same entries, `granted` being what it would grant.
- **Reading a listing.** `perms list --json` has one entry per permission in
  `permissions`, each with its `subject` (`type`, `id`, `name`, and a Data Center
  user's `username`). `--compact` gives `subjects` instead: one entry per subject with
  `subject` — written as `grant`, `revoke` and `--subject` take it, `group:tech-writers`
  or `user:alice.ng` — `type`, `name` and all its `operations`. `--subject` narrows
  either form to one subject, and `--select` reads a field out of it:

  ```bash
  confed admin perms list DOCS: --subject group:tech-writers --compact --json
  confed admin perms list DOCS: --select 'permissions[subject.name=tech-writers].operation'
  confed admin group list --match writers --json
  ```
- **The space** of a `perms` command is a `KEY:` argument (or a space URL) beside the
  subject, else `--space KEY`, else the workspace's. Users and groups belong to the
  whole site and take none. Where none is named and there is no workspace to take it
  from — at an instance root, say — `perms` exits 2 with `errors[].kind`
  `space_required`, before asking the server anything.
- **Operations** are `target:key`, repeated or comma-separated, and checked before
  anything is sent (exit 2 with the valid list):

  | | Data Center | Cloud |
  |---|---|---|
  | `space` | `read` `administer` `export` `restrict` `delete_own` `delete_mail` | `read` `administer` `export` `restrict_content` `delete` (own) |
  | `page` | `create` `delete` | `create` `delete` `archive` |
  | `blogpost`, `comment`, `attachment` | `create` `delete` | `create` `delete` |

- **Permissions or roles.** Data Center grants permissions. A Cloud site reports its
  mode (`perms list` shows it as `mode`): `permissions` takes `--op`, `roles` takes
  `--role`, and `transition` takes both. The other one exits 9 and names the right flag.
  On Cloud a revoke deletes nothing unless the subject holds every operation named.
  The live Cloud tests run on a site with roles (groups, roles, and the user commands'
  exit 9, verified 2026-12-01); the `permissions` mode is checked against recorded
  answers only.
- **`--dry-run`** on every write reads what it needs to check the request (the role
  mode, the role named) and reports `planned` — what it would do — without sending
  anything that changes the server.
- **Confirmations.** `user delete`, `group delete` and `perms revoke` ask on a terminal;
  `--yes` skips the question, and without a terminal (or with `--json`) they go ahead.
- **Releases.** On Data Center, users and groups need 8.4 or later and space permissions
  9.1 or later; an older server exits 9 before anything is sent.
- **Cloud users** are Atlassian accounts that belong to the organization, so creating,
  changing, disabling or deleting one exits 9: that is done in admin.atlassian.com or
  through the Organization API. Groups and space access work.
- **Exit codes.** 3: the credential is not an administrator's. 4: the user or group
  already exists (a group: `kind` `group_exists`). 6: no such user (`unknown_user`),
  group, space or role.

The JSON `result` carries `action` (`group.create`, `perms.grant`…) and the fields of
[admin.schema.json](reference/json/admin.schema.json).

## confed open

Open a page in the browser using the stored base URL. Omit the page to open the space.
`--print` prints the URL instead of launching anything.

```bash
confed open "Team Handbook/Onboarding.md"
confed open 163842 --print
confed open --print --json | jq -r '.result.url'
```

## confed whoami

Verify the credentials and report the user and the server's capabilities. The cheapest
possible CI probe: exit 3 means the token is wrong or expired.

```bash
confed whoami
confed whoami --json | jq '{user: .result.user.display_name, flavor: .result.flavor}'
confed whoami --json | jq -e '.result.capabilities.inline_comment_create'  # 1 on Data Center
confed whoami --probe-move --json | jq -r '.result.capabilities.move_between_spaces'
```

`--probe-move` also asks whether `confed instance mv` can move pages on this server
(`available`, `web_action`, `web_action_refused`, `unavailable`, `unknown`). It sends a
move request for one of this workspace's pages, under a target that cannot exist.
Nothing moves, but it is a write request against a real page, so it is never sent
unasked.

## confed config

Inspect and change stored settings. Writable keys are `space`, `concurrency`, `editor`,
`comments.marks` (`full`, `ids` or `off` — how inline comments are shown in page bodies),
`base_url`, `flavor` and `rules_page_id` (the page that holds the space's
[rules for agents](#rules-for-agents-rules_page_id)).

| Flag | Meaning |
|---|---|
| `--list` | Show every resolved value and where it came from. Secrets show as `***`. |
| `--get <KEY>` | Read one value. |
| `--set <KEY> <VALUE>` | Write one value. `--set rules_page_id` with no value opens a page picker. |
| `--no-keychain` | Move the credential into `.session.db` so reading it never prompts. |
| `--force-keychain` | Move the credential back into the OS keychain. |
| `--unset <KEY>` | Remove one value. |

```bash
confed config --list
confed config --set concurrency 4
confed config --list --json | jq -r '.result.entries[] | "\(.key)=\(.value) (\(.source))"'
```

### Rules for agents: `rules_page_id`

A space can keep its own rules for coding agents — house style, what not to touch, who to
ask — on an ordinary Confluence page. Name that page and confed copies its content, as
Markdown, to the top of `CLAUDE.md` and `AGENTS.md`, above the generated contract. Claude
Code reads the first file and Codex the second, so either agent starts every session in
the workspace with the same rules, and the team edits them in one place.

```bash
confed config --set rules_page_id 163842             # by page id
confed config --set rules_page_id "Agent rules.md"   # or by the page's path
confed config --set rules_page_id                    # or choose it from a list
confed config --unset rules_page_id                  # take the rules out again
```

With no value, `--set rules_page_id` opens a picker over every page of the space: the
page tree, a preview of the page under the cursor, and a search box. Type to narrow the
list to the pages whose **title** contains every word you typed, in any order and any
case; `↑` `↓` move, `Enter` chooses, `Esc` clears the search and then cancels. The picker
needs a terminal; without one (or with `--json`) the command exits 2 and asks for the id.

The page has to be one this workspace knows (exit 6 otherwise — `confed fetch` first if it
is new on the server). A page that has been fetched but not pulled is accepted with a
warning, and its rules arrive with the next `confed pull`.

What is copied is the page **as last synced with the server**, not the working file: an
unpushed edit, or a merge left half done, never becomes an instruction. So the copy
changes only when `pull` or `push` moves the page (or the setting changes), and when it
does the command says so in its warnings — an agent already at work has the old rules in
its context and should read the file again. Links and images in the page are rewritten to
work from the workspace root. The copy sits between `<!-- confed:rules … -->` and
`<!-- /confed:rules -->`; do not edit it there — `confed doctor` reports a copy that has
drifted from the page, and `--fix` restores it.

The setting is stored in the workspace only (it has no flag or environment variable), and
`.state.db` is not committed, so each clone sets it once. Bear in mind what it means:
anyone who can edit that page can change what agents in this workspace are told to do.

## confed doctor

Check connectivity, credentials, and local state. Each check reports `pass`, `warn` or
`fail` with a specific next step; any failure exits 1. `--fix` applies the safe repairs:
`.gitignore` entries, missing or stale agent docs, and a rules copy that has drifted.

Checks cover the workspace root, `.state.db` integrity and schema version, `.gitignore`
coverage, the stored credential and its backend, keyring availability, `.session.db`
permissions, hand-edited frontmatter, unparseable page files, fetch age, the agent
contract files, a converter round-trip self-test, and a live `whoami` against the server.
`--offline` skips the server. `--probe-move` adds the "move between spaces" check,
which sends the same request as `whoami --probe-move`.

The agent-docs check warns both when `CLAUDE.md` / `AGENTS.md` are missing and when
they were written by a different confed than the one running — the version is stamped
into the first line of each file. `--fix` rewrites them in either case; see
[`confed version`](#confed-version) for reading what changed first.

Once a [rules page](#rules-for-agents-rules_page_id) is set, an "agent rules" check
compares the copy at the top of both files with that page: it warns when they differ
(`--fix` copies the page again), when the page has not been pulled, and when the
workspace has no such page.

```bash
confed doctor
confed doctor --fix
confed doctor --json | jq -r '.result.checks[] | select(.status!="pass") | "\(.status)\t\(.name)\t\(.detail)"'
```

## confed export

Write pages out in another format, from local state — no server access needed.

| Flag | Meaning |
|---|---|
| *(positional)* | Paths or globs to export. |
| `--format <html\|storage>` | Output format. Default `html`: a readable page rendered from the page's Markdown, code as text; a block kept as a `confluence` fence shows its markup as code. `storage` is the markup exactly as the server keeps it. |
| `--out <DIR>` | Output directory. Default `export`. |

```bash
confed export "Runbooks/**" --format html --out /tmp/runbooks
confed export --format storage --json | jq -r '.result.exported[].out'
```

## Flags about confed itself

They stand in for a command, and need neither a workspace nor credentials. Each takes
`--json`.

| Flag | Prints |
|---|---|
| `--version`, `-V` | The version. The long form adds the commit, the time of the build and the compiler. |
| `--changelog` | The release notes of this version. |
| `--full-changelog` | The release notes of every version. |
| `--agents-help` | Everything an agent needs, as one Markdown document: the rules of a workspace, as in its `CLAUDE.md`, then every command with its flags. `--flavor dc` gives the rules for Data Center. |
| `--help`, `-h` | Help for people: of confed, or of the command it follows. |

```bash
confed --version
confed --agents-help
confed --full-changelog --json | jq -r '.result.changelog[].version'
```

## confed version

Report what this binary is, and what changed in it. Needs neither a workspace nor
credentials.

| Flag | Meaning |
|---|---|
| `--changelog` | Also print the release notes for this build. |
| `--changelog --since <VERSION>` | Print every release newer than `<VERSION>` instead — what an upgrade from it brought. A `--since` that is not a version number exits 2. |

Three versions make up the compatibility contract, and all three are reported here:
the binary's own release, the `--json` envelope schema (`json_schema`), and the highest
`.state.db` schema this build understands (`state_schema`). Beside them are the commit it
was built from, the time of the build and the compiler (`commit`, `built`, `rustc`).

```bash
confed version
confed version --changelog
confed version --json | jq -r '.result | "\(.version) envelope=\(.json_schema) state=\(.state_schema)"'
confed version --changelog --since 0.1.0 --json | jq -r '.result.changelog[].version'
```

The release notes are compiled into the binary, so this works offline and outside a
checkout. That is what makes it usable from the generated `CLAUDE.md` / `AGENTS.md`
contract: those files record the confed that wrote them, and an agent that finds a
different `confed version` reads `--changelog --since <stamped version>` before
trusting them, then runs `confed doctor --fix` to regenerate them.

An empty answer is not an error: `--since` the current version exits 0 with an empty
`changelog` array and a warning on stderr.

## confed commands

Every command, with its arguments and flags. `--help` is one command at a time, written
for a reader; this is all of them in one result, for a program, read off the definition
of the binary that prints it. Needs neither a workspace nor credentials.

```bash
confed commands --json                     # the whole tree
confed commands admin perms --json         # one command, and those below it
confed commands admin                      # a usage line per command, for people
confed commands admin perms copy --select 'commands.0.flags[required=true].long'
```

`result.commands` is a list of commands, each with `name`, `path` (`confed admin perms
copy`), `about`, `aliases`, `args` (positional: `name`, `required`, `multiple`, `help`),
`flags` (`long`, `short`, `value` — the name of the value it takes, null for a switch —
`required`, `multiple`, `help`, and `values`, `default` and `env` where there are any)
and `commands`, those below it. `result.global_flags` are the flags every command takes.
A name that is no command is exit 2, and the hint lists those that are.
[commands.schema.json](reference/json/commands.schema.json) describes it.

## confed completion

Print a shell completion script for `bash`, `zsh`, `fish`, `powershell` or `elvish`. Needs
neither a workspace nor credentials.

```bash
confed completion zsh > ~/.zfunc/_confed
confed completion bash | sudo tee /etc/bash_completion.d/confed
```

## confed tui

Browse the space, read diffs, resolve conflicts and sync, interactively. It takes no
flags. Everything it does goes through the same sync engine and the same resolution helper
the headless commands use, so anything the TUI can do a script can do without it.

It needs a real terminal on both stdin and stdout and refuses to run otherwise — exit 2,
with nothing drawn into the pipe. It also fails early with the usual "run `confed init`"
error rather than opening on a blank screen. A workspace with no usable credentials still
opens: browsing, diffing and resolving are entirely offline.

```bash
confed tui
confed -C ~/docs/DOCS tui
```

## Progress

`fetch`, `pull` and `push` report what they are doing on a single line rewritten in
place on **stderr**, so stdout stays parseable:

```
Fetching 27/163  Team Handbook/Onboarding
```

The stages are `Listing pages` (no total is known until the listing returns), `Fetching`
(page bodies), `Writing` (files on disk — `Checking` under `--dry-run`) and `Pushing`.
The line is cleared when the command finishes.

It appears only when someone is watching, which means all of the following hold: stderr
is a terminal, and none of `--silent`, `--quiet` or `--json` was given. A redirected or
piped run therefore produces no carriage returns or escape codes at all, so logs and CI
output stay clean without anyone having to pass a flag.

Use `--silent` (or `CONFED_SILENT=1`) to turn it off while keeping ordinary output.

`--progress jsonl` (or `CONFED_PROGRESS=jsonl`) is for scripts: one JSON object per
line on stderr, under `--json` too, and in every space of an instance command. Each
stage is announced when it starts and when it ends, with in between at most one line
a second:

```
{"event":"stage","stage":"Fetching","total":40,"space":"ENG","elapsed_ms":1520}
{"event":"progress","stage":"Fetching","done":12,"total":40,"item":"Runbooks","space":"ENG","elapsed_ms":2530}
{"event":"stage_done","stage":"Fetching","done":40,"total":40,"stage_ms":5100,"space":"ENG","elapsed_ms":6620}
```

`stage_ms` says where a slow run spends its time. `--progress none` shows nothing.

## Known gaps

Places where the accepted command line is ahead of the behaviour, or where
[design 04](design/archive/04-command-reference.md), the archived draft of this page, describes something that has not shipped:

- **`confed doctor --fix`** repairs `.gitignore` and the agent contract files. It cannot
  repair `.session.db` permissions: it opens the session file itself, so a too-permissive
  one makes `doctor` exit 7 before any fix runs. Use `chmod 600 .session.db`.
- **`-y` / `--yes`** applies to `push --interactive` (approves every page), to
  `rm --push` (skips the "delete on the server?" confirmation), to `comment rm`, and to
  `admin user delete`, `admin group delete` and `admin perms revoke`. Nothing else
  prompts, so it has no effect elsewhere.
- **`push --force-version`** (design 04) does not exist. There is no way to push over a
  newer remote version; pull and merge instead.
- **`--json --stream`** NDJSON output (design 04) does not exist.
- **`spaces --mine`**, **`open --space` / `--comment`**, **`comment add --editor`**,
  **`export --format pdf`** and **`config --set default-labels`** are described in
  design 04 but are not implemented.
- **`errors[]` entries carry `code`, `message` and `hint` only** — the `page_id` and
  `path` fields sketched in design 04 are not emitted.

## confed instance

Alias `confed i`. An **instance root** is a directory holding one workspace per space of
one Confluence, marked by `.confed-instance.db`. Each workspace in it is an ordinary
workspace and keeps working on its own. The root adds three things: one shared
credential, commands that run in every space, and moves between spaces. Run these from
the root, or from anywhere inside it: confed finds the root by walking up, as it finds a
workspace. Design: [docs/design/07-instance-roots.md](design/07-instance-roots.md).

```
wiki/
├── .confed-instance.db           registered spaces and the move journal
├── .confed-instance-session.db   the shared credential (mode 0600), if not in the keyring
├── CLAUDE.md · AGENTS.md         the root's agent contract
├── DOCS/                         the workspace of space DOCS
├── ENG/
└── @alice/                       the personal space ~alice
```

A personal space goes to `@` and its owner's username (`@alice`): a shell expands `~`,
and on newer Data Center and on Cloud a personal key is `~` and a long id, so confed
looks the owner up. When the owner can't be found, as for a deactivated account, the
folder is named for the space, which carries the owner's display name (`@Alice-Ng`).
Only when that can't be a directory name either is it `@` and the id. Personal
spaces are cloned only when asked for (`--type personal`, or by key).

**Naming pages.** From the root, a page is a path from the current directory
(`DOCS/Team Handbook.md`), `KEY:path` (`DOCS:Team Handbook.md`), a page id, looked up in
every registered space and then on the server, or its URL: `…/spaces/KEY/pages/ID/…`,
`…/pages/viewpage.action?pageId=ID`, `…/display/KEY/Title`. A space's URL
(`…/spaces/KEY`, `…/display/KEY`) names the space: as a destination, its top. A URL of
another server is exit 2.

**Stale agent docs.** Every instance command warns when the root's agent docs, or any
registered space's, were written by another confed than the one running, naming each;
`confed instance doctor --fix` rewrites them.

**Which spaces.** The global `--space KEY` restricts a command to those spaces. Repeat
it, or separate keys with commas: `--space DOCS,ENG`. `CONFED_SPACE` does the same.

**JSON.** The envelope's `command` is `instance`, and `result.action` names the
subcommand ([schema](reference/json/instance.schema.json)). Commands that run in every
space give one entry per space:

```json
{ "space_key": "DOCS", "dir": "DOCS", "ok": true, "exit_code": 0, "result": { … } }
```

`result` is that command's own result in that workspace, unchanged. A space that failed
has `"ok": false` and `errors`, and its errors are also in the envelope's `errors`,
prefixed with the key. The exit code is 0 when every space succeeded, the shared code
when every space failed the same way, and 8 otherwise.

**Concurrency.** `--concurrency` caps requests in flight across all spaces together.

### confed instance init

```bash
confed instance init ~/wiki --base-url https://wiki.example.test
```

Creates the root and authenticates once: it asks for the token, checks it with
`whoami`, and stores it in the keyring (`--credential-store sqlite` for a 0600 file).
It writes the root's `.gitignore` and agent docs (not with `--no-agent-docs`). Run it
again on the same root to replace the credential.

### confed instance adopt

```bash
cd ~/Confluence && confed instance adopt --move-credentials
```

Makes an existing folder of workspaces a root. It registers every workspace directly
inside it, or only the `DIR`s given. All of them must be on one base URL and flavor;
otherwise it is exit 7, naming each workspace with its instance. With
`--move-credentials` (asked at a terminal), it checks the credential, stores it once in
the root, and removes each workspace's `.session.db`. `--dry-run` reports what it would
do. Each workspace's `CLAUDE.md` gains a short "Part of an instance" section.

### confed instance spaces

A table of registered workspaces: key, name, directory, pages, dirty and conflicted
pages, last fetch. `--remote` adds the server's spaces, marking those not cloned.
`--type global|personal` and `--status current|archived` filter the server's list.
`--space KEY` (repeatable) keeps only the spaces named; with `--remote` each is asked
for by its key, cloned here or not, without listing the site, so
`confed instance spaces --remote --space DOCS --json` is how to read one space's name,
type and status. A key that names no space is exit 6, `errors[].kind` `unknown_space`.

### confed instance clone

```bash
confed instance clone DOCS ENG
confed instance clone --all --exclude OPS
```

Clones the spaces that are not cloned yet, in parallel, into `<root>/<KEY>`. They use
the root's shared credential. When the root has none, because it was adopted without
`--move-credentials`, each new workspace gets its own copy of the credential used,
stored the way its source stores it. A space already cloned is skipped (`--force` initializes it
again), so a second run does nothing and exits 0. A workspace that was made but never
fetched, left by a clone that stopped, is cloned again rather than skipped. A space that fails is reported and the
rest still run; any failure exits 8. Clone flags pass through: `--no-agent-docs`,
`--no-attachments`, `--no-comments`, plus `--type`, `--include-archived` and
`--dry-run`.

### confed instance create

```bash
confed instance create NOTES --name "Team Notes" --description "…" --dry-run --json
confed instance create NOTES --name "Team Notes" --description "…" -y --json
```

[`space create`](#confed-space-create) with the root's shared credential, then
`instance clone NOTES`: the new space is cloned into `<root>/NOTES` with its home page,
registered, and listed in the root's `CLAUDE.md` and `AGENTS.md`. An agent in the root
can do it all without reading the root's session database. `--no-clone` only creates the
space; `--no-agent-docs` passes through to the clone. Before the space is created
confed also checks that `NOTES/` is free (`kind: dir_not_empty`, exit 7). The result
adds `cloned` (`dir`, `pages`):

```json
{ "action": "create", "dry_run": false,
  "space": { "key": "NOTES", "id": "600", "name": "Team Notes", "home_page_id": "9001",
             "url": "https://wiki.example.test/display/NOTES" },
  "cloned": { "dir": "NOTES", "pages": 1 } }
```

If the clone fails after the space was created, the result still has `space`, `cloned`
is null, and `errors` has `kind: clone_failed` (exit 8), saying the space exists.
`confed instance clone NOTES` then finishes the job: it clones a workspace that
was made but never fetched again, rather than skipping it as already cloned.

**With another space's permissions.** `--permissions-from SRC` then grants in the new
space what every subject holds in SRC, as
[`admin perms copy --from SRC --to NOTES`](#confed-admin) does, and nothing the new
space grants by default is taken away. `--map group:OLD=group:NEW` (repeatable) grants
what OLD holds to NEW instead, and `--create-groups` makes a NEW that does not exist
yet, with the members of OLD — so a space for a new team is one command:

```bash
confed instance create NOTES --name "Team Notes" --permissions-from DOCS \
  --map group:tech-writers=group:notes-team --create-groups -y --json
```

The result adds `permissions`: `copied`, one entry per subject as `perms copy` reports
it (`from`, `subject`, `granted`, `already_granted`, `held`), `skipped`, and
`groups_created` (`group`, `members_from`, `users`, `members`). All of it is checked
before the space is created: an SRC that cannot be read, a `--map` whose OLD holds
nothing in SRC (`kind: nothing_to_copy`) and a NEW that does not exist without
`--create-groups` (`kind: unknown_group`) are exit 6 with nothing made, and `--dry-run`
lists the groups it would make and what it would grant. A subject that fails after the
create fails alone: the result still has the space and the rest, `errors` names it, the
exit is 8, and `confed admin perms copy --from SRC --to NOTES` finishes the job without
granting anything twice.

### confed instance add / remove

`add KEY [DIR]` registers an existing workspace (default `DIR`: the key). A space
already registered in another directory is refused (exit 7); `--force` points it at the
new one. `remove KEY`
unregisters a space and leaves its files. With `--delete-files` it deletes them too, but
refuses (exit 7) while the workspace has local changes, conflicts or unsent comments.

### confed instance status / fetch / pull / push / doctor

Run the single-space command in every registered space (or `--space …`) and report the
results side by side.

- `status [--fetch] [--short] [--summary] [--exit-code]`
- `fetch [--since …]`
- `pull [--no-fetch] [--no-merge] [--dry-run] [--no-attachments] [--no-comments]`
- `push -m "why" [--dry-run] [--allow-delete] [--no-attachments] [--no-comments]`:
  `-m` is required. Every space's dry run comes first; then it asks (or takes `--yes`)
  and pushes the spaces with work. Without a terminal and without `--yes` it is exit 2.
- `doctor [--fix] [--offline] [--probe-move]` adds checks that span spaces:
  registrations, the root's `.gitignore` and agent docs, the shared credential, pages
  tracked by two workspaces, unfinished moves, and pages whose space on the server is
  not their workspace's. `--offline` asks the server nothing, in the root or in any
  space. `--probe-move` also asks whether the server can move pages between spaces:
  that sends a move request for one registered page under a target that cannot exist,
  so nothing moves, but it is a write request against a real page.

### confed instance locate / tree

```bash
confed instance locate 1002 "https://wiki.example.test/display/DOCS/Onboarding" --json
confed instance locate 1002 --remote --json
confed instance tree 1001 --depth 1 --json
confed instance tree ENG: --remote
```

`locate PAGE…` says where each page is: `space`, `dir`, `path` and `file` (from the
root), whether its workspace has it (`local`), its `state`, and `local_version` and
`remote_version`. Offline, it knows what the workspaces have pulled or fetched; with
`--remote` it also asks the server, for pages no workspace has yet and for current
versions. A page not found is `found: false`, with its error in `errors`.

`tree PAGE` (or `KEY:` for a whole space) is [`confed tree`](#confed-tree) for any
space of the instance.

### confed instance search

`confed instance search <cql|text> [--limit N]` searches every registered space. Each
result names its space, its workspace directory and its local path when pulled.

### confed instance mv

```bash
confed instance mv "DOCS:Team Handbook/Onboarding.md" "ENG:Runbooks.md" --dry-run --json
confed instance mv "DOCS:Team Handbook/Onboarding.md" "ENG:Runbooks.md" -m "ENG owns it" -y
confed instance mv 1002 ENG:                 # to the top of ENG, under its home page
confed instance mv 1002 ENG: --root          # a top-level page beside the home page
confed instance mv 1002 1004 ENG:Runbooks.md # several pages, one move
confed instance mv --children-of DOCS: https://wiki.example.test/spaces/ENG/pages/2002/Runbooks
```

Moves pages, each with every page under it, to another space. The server moves the
pages, so page ids, versions, history, comments, inline markers, attachments and labels
stay as they are. `SOURCE… DEST`: every argument but the last is a page to move; the
last is where to: an existing page (the new parent), `KEY:` (the top of that space), or
a new path, which also renames the one page moved there. `--before`, `--after` and
`--position` work as in `confed mv`.

**Several pages.** Name them one by one, or give `--children-of PAGE` and only the
destination: every page directly under `PAGE` moves, in its order; `KEY:` (or a space
URL) means every page under that space's home page. They must all be in one space. They
are one plan, checked together, one journal entry, one `resume` or `abort`, and they end
up side by side under the destination in the order given: each is moved by a request of
its own, one after the other, every one placed next to the same target. A page under
another one being moved is refused (`nested_source`): name only the one above.

**Pages not pulled yet.** The destination, a page given to `--before`/`--after`, or a
page to move may be one that no workspace has yet: given by id or URL, confed finds its
space on the server. After fetching both spaces it pulls those pages, the pages above
them and, for pages to move, the pages under them, and nothing else. They are listed in
`result.pulled`, in a dry run too: a dry run changes nothing on the server, but may add
those files.

Everything is checked before anything is written. Both spaces are fetched first, and
every problem is listed together (exit 7, or 2 for bad arguments):

- every page in the subtree, and the new parent, is in sync: no local edits, conflicts,
  unpushed comment drafts or attachment changes (`--push-first -m …` pushes them first; it cannot be combined with `--dry-run`)
- no title is already used in the destination. `--on-conflict suffix` appends
  ` (KEY)`, and `--title-map FILE` takes `{"<page id or title>": "<new title>"}`.
- the page is not a home page. A subtree holding the source's rules page needs `--yes`.
- you may update and delete the pages, and add pages where they land (where the server
  says). Restrictions in the subtree are reported, since they move with the pages.
- nothing is in the way on disk in the destination
- the pages, in every registered space, whose links the move would break

`--dry-run` stops there and prints the plan: the subtrees before and after, the titles
that change, and the pages whose links will change. A plan with more than 30 pages is
listed by its roots; `-v` lists every page. A real run asks first, or takes `--yes`.
Without a terminal it is exit 2.

A move that cannot run still returns the whole plan, dry run or not, with exit 7: the
problems are in `result.blocking`, one object each — `kind` (`home_page`,
`nested_source`, `not_pulled`, `local_changes`, `comment_drafts`, `unpushed_page`,
`attachment_changes`, `destination_parent_not_tracked`, `destination_parent_changed`,
`title_taken`, `no_permission`, `path_taken`, `linking_page_changed`), `message`, and the
page's `page_id`, `space` and `path` where there is one. A `title_taken` also has
`existing_page_id` and, when that title is free, `suggested_title`: what
`--on-conflict suffix` would call the page. Nothing is written to the server or the
journal.

Placement: `append` under a parent whose children have never been reordered lands in
title order, not last, because that is how Confluence orders siblings with no position.

Links are judged by what exists. A link whose page does not exist is left alone and
listed in `links_broken`, and a link that already reaches its page is not touched.
Pages the server changed itself, which Data Center does without saving a new version,
are listed in `links_by_server`, and their files are updated to the server's text. A
link the server's own rewrite left reaching nothing, though it reached a page before
the move, is pointed back at that page by confed even then; one it cannot repair is
listed in `links_lost`, and the move exits 8.

Links: a link by title names a space only when it is another one. So confed rewrites,
on the server, the links that change meaning: links to the moved pages from the space
they left, links from the moved pages to pages left behind, and any link naming the
source space for a moved page. Only `ri:space-key` and `ri:content-title` change, and
each page is saved once, with the `-m` message. Links the server already fixed are left
to it and listed in `links_by_server`. `--no-rewrite-links` changes none.
`--relativize` drops the space key from a link that ends up in its own space.

`--json` result: `roots[]`, `summary` (counts of pages, roots, attachments, comments,
renames, links and blockers), `pages[]` (the plan), `moved[]` (`page_id`, `title`,
`from`/`to` `{space, path}`, `version`), `renamed[]` (`page_id`, `from_title`,
`to_title`, `reason`: `conflict_suffix`, `title_map` or `destination_path` — only the
pages renamed, never the pages under them), `blocking[]`, `pulled[]`,
`links_rewritten[]` (`page_id`, `space`, `count`), `links_by_server[]`, `warnings[]`,
`journal_id`, and after a move `verified`:

```json
{ "pages": 58, "at_destination": 58, "source_remaining": ["Home.md"],
  "source_remaining_count": 1, "workspaces_clean": true, "links_resolve": true }
```

read back once the move is done: pages tracked in the destination and in no other
workspace, what the source still tracks, whether every page in both workspaces is
unchanged, and whether every link that reached a page before the move still does. No `instance status` or `doctor` is needed afterwards to check it.

`--wait SECONDS` (default 120) is how long confed waits for the server to finish a
move it has accepted. Data Center moves the pages in a background task after it has
answered. A move still unfinished by then is exit 7, and `confed instance resume`
waits again without asking the server to move anything twice.

How the pages move: through the REST move endpoint where the server has it (Cloud).
Data Center has no such REST route, so there confed uses the web UI's "Move page"
action (`pages/movepage.action`). That action keeps ids and history the same way, but
it is not a documented API, so the dry run warns about it. The form must pass
Confluence's XSRF check. confed sends `X-Atlassian-Token: no-check`, the documented way
for scripts, and if the server refuses that ("Session Expired", 403), the `atl_token`
of a session it opens by viewing the page. If the server refuses both, the move can't
be made by a script there: exit 9. Every move is read back from
the server: a page that is not in the destination space is exit 9, and one under the
wrong parent is put right. The pre-flight, dry run included, asks the server about the
subtree's root without moving it. A server that can do neither is exit 9 there, before
anything is written. Even then the dry run returns the whole plan (`result.pages`,
`links`, restrictions), with the reason in `result.blocked`. Any other problem, such as
a home page, an unpushed edit or a title collision, is reported first, together with
the server's inability (exit 7). confed never falls back to copying and deleting, which
would lose ids and history. A file that was never pushed is
moved as a file, and the next push in the destination creates it.

### confed instance resume / abort

Each step of a move is written to the journal in `.confed-instance.db` before the next
starts. A move that stops part-way exits with the cause's code, or 7, and its hint names
the journal entry.

- `confed instance resume [ID]` finishes it from the last finished step, asking the
  server where each page actually is. It is safe to run again.
- `confed instance abort [ID]` is allowed only before the server moved anything. It
  asks the server first, since the journal can lag a killed process, and undoes any
  title changes. It is refused while the server has accepted a move and not finished
  it. After that, the way back is a move in the other direction.
- `confed instance journal` lists every entry — id, step, spaces, pages, when — and
  `confed instance journal --discard ID` drops one that neither command can finish,
  leaving the server and the workspaces as they are (an unfinished one needs `--yes`).
  A plan written by a newer confed is refused (exit 7) rather than read in part.
- `status`, `pull` and `push` in a workspace an unfinished move involves warn about it.

