# ADR-0021: Small decisions

Status: accepted. Supersedes [ADR-0013](ADR-0013-small-code-decisions.md).

Decisions too small for a record of their own, by the part of confed they are in, gathered
again when the rules of [CONVENTIONS](../CONVENTIONS.md) grew to cover private docs and
tests. The code links here, as in `ADR-0021#d81`. Append new entries at the end and never
renumber. How another system behaves belongs in [`specs/`](../specs/).

## The converter

### D1

**One definition of a Markdown block.**

The renderer records the lines of every block it writes, and push splits the text into
blocks again. Both must give the same ranges, with a block owning the blank line after it.
If they disagree, an untouched block looks edited and is regenerated, and loses what
Markdown cannot say.

### D2

**What renders to nothing stays in the gap.**

Whitespace between blocks and blocks that render to nothing (the `<p></p>` spacers
Confluence writes constantly) are not in the block map. Their bytes are the gap between two
spans, which the patcher copies as it is, so they are kept without showing up in the
Markdown. A page of spacers alone has no blocks, and all of it is gap.

### D3

**A block Markdown cannot carry is kept whole.**

When a top-level block holds anything Markdown has no way to write back (an unknown macro or
macro parameter, a mention of an unknown person, a link to a page known only by an id, a
date, a status lozenge, an image size, a merged table cell, a file attached to another page,
a code sample in the language `confluence`), the whole block becomes a `confluence` fence.
Showing raw storage is better than dropping content or linking to the wrong place. Inline
styling is the exception: it may be lost, and only in a block the user edited.

### D4

**Block hashes ignore layout.**

A block's hash leaves out inline comment marks, trailing whitespace and the padding of table
columns, so commenting on a paragraph or re-aligning a table does not make it look edited.
Maps recorded before padding was left out hold the older hash: a map is accepted with
either, and the patcher hashes the base Markdown afresh rather than comparing with the
recorded hashes.

### D5

**Nesting has a limit.**

Everything that walks a page recurses, including freeing the tree, so a page nested
thousands of levels deep would overflow the stack. Beyond `MAX_DEPTH` (100; real pages reach
about twenty) storage is kept as unparsed bytes and its block preserved, and Markdown is
refused with its line. The checks that enforce this use an explicit stack.

### D6

**A stale block map stops the patch.**

Patching with a map that describes another body is the one failure that would corrupt a page
without anybody noticing. The block count, line ranges, hashes and spans are all checked
first, and any disagreement is an error that sends the caller to a full regeneration.

### D7

**Tables and lists are patched by row and item.**

In an edited table, list or task list the rows or items whose Markdown is unchanged keep
their storage bytes, inside the original container with its attributes and column widths. A
regenerated row takes the cell kinds (`td` or `th`) of the row it replaces, because
Markdown's obligatory header row would turn data into headers. When rows or items cannot be
matched one for one, the block is regenerated.

### D8

**A regenerated block takes back what its base had.**

Markdown shows an emoticon as a character, a smart link as a link and an editor panel as an
alert. After a block is regenerated, the elements and attributes its base had for them are
put back, in order and once each. An emoji typed in stays a character, a link with a new
address is a plain link, and code is left alone.

### D9

**Markup between blocks outlives them.**

The gap after a block may hold tags that close or open a layout section. When the block is
deleted or regenerated, a gap that holds markup is still written, or the body would no
longer be balanced. A gap of whitespace is dropped.

### D10

**Comment marks come from a second render.**

A commented block is rendered twice: once plain, and once with a private-use character
wherever a marker opens or closes. The positions are carried over to the plain text by
aligning the two, so the block reads and hashes as it would without marks. Marks nest, stay
outside code, contain no newline and no `--`, and are dropped when they would change how the
block parses.

### D11

**A mark never opens a line.**

CommonMark reads a line that begins with `<!--` as an HTML block, which would change the
paragraph. A marker at the start of a line's content moves to the end of the previous line,
or one character into a block's first line. A marker the user typed there is moved the same
way, and on push the opener goes back in front of that character, so a mark on `Welcome`
covers the whole word.

### D12

**A `<details>` is one block whatever blank lines it holds.**

CommonMark ends an HTML block at a blank line, so the body of a `<details>` parses as blocks
of its own. They are gathered up to the closing tag, because an `expand` macro is one block
of the page.

### D13

**What only looks like HTML is text.**

`Vec<T>` or a stray `</u>` in prose is a tag to CommonMark, and sent as one it is an element
that never closes: Confluence refuses the whole body. Inline tags with no partner, and HTML
blocks that are not well-formed, go up as the text they were written as. Such a block is
read again as Markdown with the `<` of every line escaped, because each line could otherwise
start an HTML block again, one recursion deeper. A list item that held only such a line is
not wrapped in a `<p>`, which the next round trip would take away.

### D14

**The pretty-printer moves only whitespace no renderer shows.**

A preserved block is laid out across lines because somebody is expected to edit it.
Whitespace moves only where the parent is a block container and every sibling is
block-level. Between inline elements a newline would show as a space, and the children of
`ac:link` and `ac:image` are not laid out as XHTML at all. A no-break space between blocks
is a gap the page shows, so it stays.

### D15

**Links to local pages.**

A page link becomes a file link only when it names a page of this workspace, and a link that
names another space is never taken for a local page of the same title. An anchor keeps its
name, its spaces percent-encoded rather than hyphenated. Many Markdown editors
percent-encode a path with a space, so the encoded and the plain path name the same page.

### D16

**A no-break space is a plain space.**

`&nbsp;` is invisible in Markdown and would trip up every comparison, so it is read as a
plain space and collapsed with other whitespace. Every other named character is content and
becomes itself, the invisible ones (`&shy;`, `&zwnj;`) and the wide spaces included.

### D17

**Admonitions and alerts.**

`info`, `note`, `tip` and `warning` each read as an alert that writes back as the same
macro; `note` is `IMPORTANT`, the keyword left over. A `panel` has no severity, so it reads
as `NOTE` and comes back as `info`. The title is on the alert line only: were a bold first
paragraph taken for the title, a panel whose body is one bold paragraph would lose its body.

### D18

**Escaping is conservative.**

Only characters that would be read as Markdown where they stand are escaped, so `snake_case`
and `~5 min` stay readable. Every tilde of a run is escaped, because a bare last one could
pair with a real `~~` beside it.

### D19

**Wide table columns stay ragged.**

Columns are padded to line up, but to 60 columns at most. Padding every row to one very long
cell is harder to read, and makes the diff of a one-word edit span the whole table.

### D20

**Generated storage is checked block by block.**

Each block's storage is checked as it is written, so an error names the Markdown line that
caused it and not a byte offset in storage nobody has seen.

### D21

**Attachment names in links.**

A path into the page's sidecar directory is a file name to its end. `%` and `#` are
percent-encoded on the way down and decoded on the way up, or a link would read them as an
escape and a fragment. A bare name is an attachment in an image, where it can only be a
file, but not in a link, where it is far more likely a page.

### D22

**The public API is what confed-core needs.**

Every public item of a crate on crates.io is a semver commitment. How conversion works (the
parser, the tables of macros, the two directions) is private, and tests that need it live in
the crate.

### D23

**Bare addresses are text.**

Autolinking is off: Confluence stores a bare `www.example.com` or `bob@example.com` as text,
and links come down written as links, so an edit must not turn an address into one.

## The client contract, and the tests of the core

### D24

**The interrupt test runs in its own process.**

A Ctrl-C request is one process-wide flag, and any engine running while it is raised stops.
The end-to-end tests are one binary that runs tests in parallel, so this test starts the
binary again for itself alone, with an environment variable that tells the child to do the
work.

### D25

**Listings return a whole Vec.**

ADR-0014 describes list operations as streams. The client returns `Vec<T>` and follows the
pages itself: the summaries of a space of 10,000 pages are a few megabytes, and a plain type
keeps the mock and the error handling simple. The large payloads, bodies and attachments,
are still fetched one at a time, and downloads go straight to disk.

### D26

**A gateway's 502 to 504 is a network failure.**

After the retries, such an answer says that something in front of Confluence cannot reach
it. For the user that is the network (exit code 5), not an answer from Confluence.

### D27

**A stale version is recognised by the server's own messages.**

Some servers refuse a stale update with a 400 instead of a 409. Only the messages in the
JSON error body decide. A 400 that merely mentions a version, such as a macro's, is another
refusal, and calling it a conflict would send the user to pull for nothing. The body is
judged as it came, before it is prefixed and cut short for the error message.

### D28

**rustls on ring.**

rustls 0.23.48 deprecated its ring provider, which has no post-quantum key exchange. ring
stays until the move to aws-lc-rs, which changes the release builds and the licences
shipped, and so is a change of its own.

### D29

**Credentials do not outlive their use in memory.**

`Secret` overwrites itself when dropped. The strings that an Authorization header is built
from, and confed's copy of a request body that may hold a password, are wiped too, so that
no core dump or swap file keeps them. reqwest marks its own copy of the header as sensitive
and keeps it out of its logs.

### D30

**Jitter from a xorshift generator.**

Retry delays are uniform between zero and the backoff, so that clients do not retry in step.
That needs no quality randomness, so a few lines of xorshift seeded from the clock replace a
dependency.

### D31

**A 429 slows every request of the client.**

Clients start with no gap between requests. The first 429 sets a gap of 100 ms, each further
one doubles it up to 2 s, and successes narrow it again. Doubling alone would leave a gap of
zero at zero. `Retry-After` holds back every request, not only the one that was refused, so
the refused request does not wait a second time on its own.

### D32

**A request is limited by what it waits for.**

One deadline for the whole client would also cover attachment transfers, and a large file on
a slow line would always run out of it. An API call is limited as a whole. A transfer is
limited only by silence: how long no byte moves, and for an upload also how long the server
takes to answer once it has the file.

### D33

**A path that climbs is refused.**

Ids from files and answers go into request paths as they are. An id that is or contains `..`
would name another endpoint of the same server, with the credential. Such a path is refused,
also when the dots are percent-encoded.

### D34

**The credential goes to one origin.**

Links in answers can name any host: a proxy's own name, a misconfigured base URL, a media
server. The Authorization header is added only for the scheme, host and port confed was
pointed at, or the same host upgraded from http to https. A next-page link elsewhere is
followed on the configured server, with only its path and cursor. A download elsewhere is
fetched without the credential.

### D35

**No lock is held across an await.**

`ConfluenceClient` needs futures that are `Send`. The temporaries in the scrutinee of an `if
let` live for the whole block, so a lock taken there would be held across the sleep. The
wait is bound to a variable first.

### D36

**What is sent again after a failure.**

A 429 is a refusal, nothing was done, so any request is repeated. A 502 to 504 says nothing
of the sort: the gateway may have given up while Confluence did the work, so only a read or
a delete is repeated; a second create would make a second page. The same goes for a timeout.
A request that never connected is always repeated. A delete that is repeated after a gateway
error and gets a 404 is done: the first attempt reached Confluence.

### D37

**A download takes its name only when it is whole.**

A download is written beside its destination under a name that is hidden and has its own
suffix, so that no scan of a sidecar takes it for content whichever half of the name it
looks at. It is synced to disk before the rename, so a crash cannot leave an empty file
under the attachment's name. A failed download is removed, because the next push would
otherwise offer it.

### D38

**A listing that is cut short is an error.**

A listing that does not end within 10,000 requests, or hands out the same next page twice,
fails. Returning what was read would pass a partial list for the whole, and for a page
listing the rest of the space would be taken for deleted.

### D39

**A change that cannot be placed counts for every page.**

The search for changed comments and attachments may return a hit that does not say which
page it is on. It is looked up. When that does not say either, the answer is "any page": a
change that is left out would read as "nothing changed".

### D40

**The mock's storage rules read no shared state.**

`MockClient::stored` is called with the state lock held as well as without it. Its switch is
an atomic flag outside the state, because taking the lock again would block for ever.

## The Cloud and Data Center clients

### D41

**A refused label does not undo a created page.**

Once the create has been answered, the page exists. An error for a label the server then
refuses would hide the page's id from the caller, who would create the page again. The page
comes back with the labels it has, the failure is logged, and the next push adds the rest.

### D42

**A password is wiped from the request body.**

The password of a new user is copied into the JSON body, a plain string that outlives the
zeroizing `Secret` it came from. That copy is wiped as soon as the request has been sent,
whether or not it succeeded.

### D43

**A server that hides its version is tried.**

An operation newer than the server's release is refused before anything is sent, with the
release it needs. When the applinks manifest gives no version, the request goes out and the
server's own answer decides.

### D44

**Waiting for a background task ends without an error.**

A background task is polled five times 100 ms apart, then every 500 ms, for at most two
minutes. After that the client returns success: it knows of no failure, and the caller of a
move reads the pages back anyway, for as long as its user told it to.

### D45

**A page without a known space key is still a page.**

v2 answers name a page's space only by number. When the key cannot be looked up, it is left
empty and the page is returned: its content is more use than an error. A search, which
cannot work without the key, does fail.

### D46

**A revoke finds everything before it deletes anything.**

Cloud deletes permissions one at a time, by id. All ids are looked up first, so a permission
the subject does not have stops the revoke while nothing has changed, rather than half way.

### D47

**Authors on Cloud stay account ids.**

v2 names authors only by account id. Turning each into a name would cost a request per page
or comment, so the id is passed on, and callers that show a name look it up.

## Workspace, state and files

### D48

**The lock file stays.**

The workspace lock is an operating-system lock on `.confed.lock`, which the system releases
however the holder exits, so there is no stale lock to judge or reclaim. The file is never
truncated on open or removed on release: removing it would let one process lock a fresh file
while another still holds the old one.

### D49

**A 403 is a permission, not the credential.**

A forbidden answer (403) means the credential works but lacks a permission, so it maps to
exit 7 with the kind `no_permission`, and its hint sends the user to a space administrator,
not to `confed init`.

### D50

**A comment marker is one line.**

Each entry of a comment sidecar starts with an HTML comment that is parsed line by line. A
line break inside a value, such as the text around an anchor at the end of its paragraph, is
written as `\n`; a marker broken over two lines would hide the comment.

### D51

**What counts as a page's content.**

A page's content hash decides whether it has local edits, so it leaves out what is not an
edit: the `confed:` block, YAML formatting, label order, line endings, blank lines before
the body, the trailing newline, and the column padding of tables. Bases recorded before
table padding was left out hold the hash of the body as it was; that hash still counts as a
match, so an upgrade does not mark pages as modified.

### D52

**Additive tables need no schema version.**

A table an older confed can ignore is created with `IF NOT EXISTS` on every open and does
not raise the schema version. An older confed refuses a database with a higher version, so
raising it would lock out users who switch between versions.

### D53

**Databases with page bodies are private.**

`.state.db` and `.pages.db` hold page bodies and comments, so on Unix they are created with
mode 0600, as the credential file is.

### D54

**The index generation moves on a rollback.**

The conversion context is cached while `index_generation` stays the same. A rolled-back
write may already have been read into a context, so a rollback also moves the generation.

### D55

**A migration is one transaction.**

The schema is migrated in one transaction under the write lock. A crash or a full disk
halfway leaves the database as it was, not with some of the new tables and a version that
claims all of them, and a second confed waits and then finds the work done.

### D56

**A corrupt body is an error, never an empty page.**

A stored body that does not decompress is reported as an error: read as empty, the page
would look emptied on purpose and the next push would send that. The queries that skip
bodies select an empty blob (`X''`) in their place, and only that reads as an empty string.

### D57

**No half snapshots in the page cache.**

The cache stores a page's attachments and comments together, as seen at one version.
Refreshing one of them updates only an existing snapshot of that version; writing a new row
with the other half missing would later restore as "this page has none".

### D58

**Attachments are hashed in chunks.**

An attachment may be larger than the memory confed should take, so its hash is computed from
64 KiB chunks and never from the whole file in memory.

### D59

**What is an attachment in a sidecar.**

confed's own files, dot-files and unfinished downloads are left out where the sidecar is
compared with the server's list, not in the uploader, so `push --dry-run` does not offer
them either. Whether a recorded attachment was deleted is asked of the disk, not of that
filtered list: a dot-named attachment is there all the same, and calling it deleted would
remove it from the server.

### D60

**A resolution is checked again under the lock.**

The caller reads a conflicted page before the lock is taken, and another confed may pull or
push it in between. The record and the file are read again under the lock, and a page that
moved on is refused; writing the old state back would undo the other run.

### D61

**A resolved conflict is a local edit.**

Resolving a conflict clears the conflicted state but leaves `markdown_hash` at what the last
sync wrote. The page then shows as modified and is pushed; adopting the new hash would mark
it clean and strand the merge on disk.

### D62

**Moving a file is not renaming the page.**

A file name is the slug of a title and may differ from it. Moving a file to another folder
under the name it has keeps the page's title; only a new name gives a new title.

### D63

**A local move is all or nothing.**

A move takes the page file, its sidecar and its children's folder. When one of them cannot
follow, what already moved goes back: a page apart from its attachments and children is
worse than a move that was refused.

### D64

**Files on disk keep their names.**

Every tracked page keeps the name it has on disk, and those names are reserved before any
other is given out, so a page renamed on the server or a new page never takes a sibling's
file. The exception is a page renamed on the server whose slug is still the one derived from
the title it last synced: its file follows the new title. A name the user chose stays.

### D65

**A page with an unlisted parent is placed at the top.**

The parent of a page may be missing from the listing: a folder, or a restricted or trashed
page. Such a page is placed at the top of the workspace, so name collisions are resolved
there against the top-level pages, not among the children of the unseen parent.

### D66

**One keyring entry per token without a user.**

A keyring entry is named after the server and the user. A Data Center personal access token
has no user, so its entry carries a fingerprint of the token; otherwise two workspaces on
one server would share an entry and the second `init` would replace the first's token. The
entry's name is recorded in the credential database, and one saved before that was recorded
falls back to the server and user.

### D67

**The credential file is private from its first instant.**

The credential database is created empty with mode 0600 before SQLite opens it. Left to
SQLite it would exist with the umask's mode until it was restricted, and a process that
opened it then could read the token written afterwards. Windows has no such mode; the file
inherits the directory's access list there.

### D68

**An occurrence that is left is not assumed to be the comment's own.**

When a comment's text occurred several times and some of those are gone, the commented one
may be among them. An occurrence that is left counts as the comment's own only when the text
around it still resembles the recorded context, and, where the old body is at hand, only
when a diff of the two bodies maps the comment's line to it. Two alike paragraphs share most
of their context, so resemblance alone is not enough.

### D69

**Fuzzy anchor search tries several widths and aligned starts.**

The common edit adds or removes a few words inside the commented text, and a window of the
original length never scores well against that, so windows from three quarters to twice the
length are tried. Starts are a coarse sweep plus every place the anchor's first words
appear, because a window that begins a few characters early drops below the threshold.

### D70

**Similarity is measured in one pass.**

Every pull checks every orphaned anchor again, so a page with many must stay fast. All
widths from one start are prefixes of the widest window, and a bit-parallel longest common
subsequence (Hyyrö, 2004) scores every prefix in one pass, where a diff per window took
about half a second per anchor on a long page. A test holds the time under a budget: 250 ms,
or 450 ms in a debug build, which takes up to 300 ms on a busy machine.

### D71

**A page id edited by hand is tampering, not a deletion.**

When a base record has no file under its id but its file is there naming another page, the
`page_id` was edited by hand. The page is reported as tampered with; reported as deleted, a
push with `--allow-delete` would remove the real page.

### D72

**A page a file names is never listed as new.**

After `.state.db` is rebuilt there are no base records, while every file still names its
page. Those pages are shown as untracked, which the next pull adopts, and not a second time
as new pages of the server.

### D73

**A page gone on both sides has no local work.**

A page whose file was deleted here and which is gone from the server too has nothing left to
lose, so it is not marked as having local changes and the next pull forgets it.

### D74

**Personal spaces go to an `@` directory.**

The key of a personal space starts with `~`, which a shell expands to a home directory. Its
workspace goes to `@name` instead: no space key can have an `@`, and the name never needs
quoting.

### D75

**How the rules page is copied into the agent files.**

The rules at the top of `CLAUDE.md` and `AGENTS.md` are the page as last synced, rendered as
seen from the workspace root so its links and images work there. A line of the page equal to
the closing marker is dropped, since it would end the copy early. Only the rules block of a
file is replaced; the file is then written as it is and not merged as a contract, which
would put a contract inside a contract.

### D76

**A contract file somebody wrote keeps their text.**

An agent file confed wrote whole is replaced on the next write. In a file somebody else
wrote, the contract goes into a marked block after their text and is replaced in place from
then on.

### D77

**Copies of a secret are secrets.**

A keyring call runs on its own thread and needs its own copy of the credential. That copy is
a `Secret` too, so it is wiped from memory when it is dropped.

## Fetch, pull, push and moves

### D78

**The base moves only to what the server confirmed.**

The base of a page is a fetch result or a push response, never a local edit. After a merge
it is the server's text, not the merged file: the local half stays an edit on top of it, so
the next push sends it, where a merged base would mark the page unchanged and leave that
half on disk for a later pull to overwrite. A version or marker that posting a comment
creates is taken into the base only when nothing else changed; anything more is somebody
else's edit, which `pull` merges.

### D79

**A file is replaced whole or not at all.**

Every page file and `comments.md` is written to a temporary file, synced, renamed into
place, and its directory synced. Without the first sync a crash after the rename could leave
an empty file, because the rename can reach the disk before the data does. A failed write
removes its temporary file, so a scan never finds one.

### D80

**What could not be read is owed, never guessed.**

A failed request means "not known", not "this page has none": what is stored stays, and the
fetch queue remembers what is still owed, by page and by part (body, attachments, comments).
A page whose body is owed is left alone by `pull`, since writing the previous text would
stamp it with the new version and nothing would ever notice. The page cache takes a snapshot
only of what was read, and losing the cache costs requests, not correctness. Work owed for a
page that is gone is dropped, or it would fail on every fetch.

### D81

**Marks say since when attachments and comments are current.**

Attachments and comments change without a new page version, so each has a mark: the time of
the last check, taken before anything is asked so that no change falls between two checks,
and moved once everything found is in the queue. The next check searches from the oldest
mark, less an overlap for the search index catching up, and re-reads the pages found and
every page no mark covers: one restored from the cache without its own mark, or back in the
listing after being gone. A mark well in the future was written by a clock since set back
and covers nothing. The search cannot show a deletion, so a page named in the scope, and
every page under `--force` or `--reset`, is asked for itself, and `pull` tends the sidecar
of every page in scope, not only of those whose text changed.

### D82

**Only the server's word marks a page deleted.**

A page missing from a listing is asked for by itself, and is marked deleted only when it is
not found, trashed, archived, deleted or in another space; when the question fails, the next
fetch asks again. If more than half of the tracked pages (and at least five) would go, the
fetch is refused: another site behind the same URL, or an outage that answers 200, is far
more likely than an emptied space. Nothing is marked then, so the next pull removes nothing;
`--allow-mass-delete` overrides.

### D83

**A page that leaves the workspace's scope is treated as removed.**

A workspace bound to part of a space (a root page, a label) stores only that part, and the
rest of the listing is not taken for deleted. A tracked page moved out of the root's
subtree, or whose label was taken off, goes as if it had been removed: a frozen copy that
nothing updates would be worse.

### D84

**One failure is reported with the results, not raised.**

A page, attachment or comment the server refuses is listed under `failed` or as a warning,
and the run goes on: what was already sent or written must reach the caller. When a comment
draft in a page body is refused, the remaining drafts of that page wait in the file.

### D85

**A stopped run leaves whole pages.**

Requests run concurrently, but one writer stores the results, and everything read for one
page goes into the state as one transaction: a body never lands without the attachments and
comments read with it, and a set of comments is replaced whole or not at all, because half a
set loses threads. The listing is one write too. After Ctrl-C what is in flight is stored,
nothing new starts, and the rest stays queued.

### D86

**A pull never overwrites work it has not seen.**

A page whose local work would be lost is left as it is and named, and everything else is
pulled. A file changed since the scan is left for the next pull, as a pull can run for
minutes between the two. A file that names a page the state does not know (a fresh clone, a
deleted `.state.db`) cannot be compared, so `pull` fetches the version the file names and
records that as its base: its edits then show as edits. If that version cannot be read, the
file stays untracked and only `--force` replaces it. Because a page is identified by its id,
the user may rename or move its file, and that choice is recorded before placements are
planned.

### D87

**Where a page sits is remote work too.**

A move, a rename or a reordering on the server need not raise the version, so the page looks
current. It must still be followed: a file left with the old parent or title would make the
next push of the page undo the server's change. A clean page is rewritten at its new place,
also when only a parent above it moved; one with local edits goes through a merge, which
keeps the edit whole and takes the server's place.

### D88

**A conflicted page waits for `confed resolve`.**

A conflicted file holds the markers of the last merge. Merging over it again would take the
markers for local text, giving a "clean" merge that push would upload, so `pull` leaves the
page alone, says so when the server changed again, and lists the page as conflicted until it
is resolved. A push refuses any body that still holds a conflict hunk, whatever the recorded
state, as an edit after `confed resolve` can leave one behind.

### D89

**A page that moves brings its sidecar, and takes nobody's place.**

The sidecar goes first, so attachments and unsent comments are where the rest of the pull
looks for them, and a pull cut short there is finished by the next one. The old file goes
right after the new one is written, because two files must not name one page. Pages can swap
titles, so one page's old path can be another's new one: a file or sidecar that another page
claims is not removed, and a page whose sidecar cannot follow downloads its attachments
again rather than take what it finds at the new path for its own. A page is never written
over another tracked page's file that has local changes or stays where it is. When both
sidecars exist, the copy at the destination wins, as the pull has just written it.

### D90

**A file is rendered again when its inputs change.**

A better converter, or a mentioned person who can now be resolved, makes a clean file out of
date though neither side moved; the render key detects it. The page is rendered again only
when there is nothing local to lose, or the difference would look like an edit the user did
not make, and only from a stored body, as rendering a metadata-only record would write an
empty page over a good file. A mention that cannot be resolved keeps its storage markup,
which loses nothing.

### D91

**In a sidecar, confed replaces and removes only its own copies.**

A file in a sidecar whose hash is not the one confed recorded when it wrote it is local
work: it is neither overwritten nor removed, and a warning says so, unless `--force` or
`--reset` discards local changes. A missing file is local work as well, since that is how
removing an attachment starts. The hash stays with the name even when the file is deleted
and attached again under a new id, and the attachment list is replaced in one transaction,
or confed would forget which copies are its own. Before downloading, the page is asked for
its attachments again: the state keeps no download links, and a file deleted since the fetch
is then not waited for.

### D92

**An attachment removed on the server is remembered until a pull.**

Between the fetch that sees an attachment gone and the pull that takes its copy away, the
copy looks like a new file. The state notes the removal, and a push skips that file:
uploading it would quietly undo the deletion.

### D93

**A comment is never attached to the wrong text.**

A mark is written only where the anchor's text sits verbatim: a fuzzy hit gives a start but
no trustworthy end, and may be markup in a preserved block. A mark in the file is the
authority for where its comment sits, though it can start a character or two late, as a mark
cannot open a line. A comment that cannot be located with confidence, or whose marker the
page as last synced lacks, is flagged orphaned, never deleted. A conflicted file keeps only
the user's drafts, since it holds two candidate texts for a span. A draft in a paragraph
with unpushed edits is refused, because Confluence checks the selection against its own
copy.

### D94

**Unsent comment work is local work.**

Drafts and resolve requests survive every refresh of `comments.md`; only `--reset` drops
them. A page deleted on the server is not removed while it has any, unless `--force` or
`--reset` says so. Drafts on a page that is gone or not tracked are reported as failures
rather than dropped without a word.

### D95

**A new page's id reaches its file before anything else.**

After a create, everything but the id can fail and be redone; a page its file does not name
would be created again. The file is read again before it is written: one saved while the
request was out is a newer edit, so it keeps its text and gets only the managed block, while
the base stays what was sent. The page then reads as modified, and the edit goes up with the
next push.

### D96

**A page create is journaled before it is sent.**

A lost answer or a killed process can leave a page on the server that no file names. The
title, parent, body hash and time are recorded before the request, and the record goes once
the id is in the file, or when the server refuses outright. On the next push a page with
that title under that parent is taken up only if its body is the one sent, or, as a server
may rewrite bodies on save, if it is still at version 1, by this user, and no older than the
request (less ten minutes of clock skew). Anything else is somebody else's page and is left
alone. Its base is what was sent, so a file changed since still owes that change.

### D97

**A comment is journaled before it is posted.**

As with a page create, a draft whose earlier attempt is on record is first looked for on the
page: same thread, same body, not known here. After each post the draft leaves
`comments.md`, or its mark in the page file gets the comment's id, so a failure part-way
posts nothing twice. The page file is read again before each draft, because taking in the
version the last post created can render it again and move the drafts that follow.

### D98

**After an update the base follows, even when the labels fail.**

The page update and its label changes are separate requests. Once the update succeeded the
base must take the new version, or the next push would be refused as stale against a version
it made itself. If the labels fail, the base records the labels the server has, so the
difference is still there for the next push.

### D99

**A push regenerates only the blocks that changed.**

Untouched blocks are copied from the base byte for byte, because Markdown cannot carry
everything storage holds. The block map stored at pull can stop fitting the base's rendering
(a linked page renamed, a mention resolved, a newer converter), so patching is tried again
with the map of today's rendering. Only then is the whole body regenerated, with a warning,
as formatting may be lost in blocks nobody touched.

### D100

**A push marks every open comment, whatever the file shows.**

Marks are a display layer: switching them off, pulling without comments or deleting a mark
by hand must not make an edit drop the comment's marker from the page. The upload is built
with every open comment marked, those the file does not show being placed where their text
is found again. A comment whose text is gone, or cannot be told from other occurrences, is
left out and named in a warning, as the push orphans it. Marks of another page's comments,
brought in with pasted text, are taken out.

### D101

**The order of a push.**

Pages are created parent first, updated, then deleted child first, so no page is without its
parent and no parent goes from above its children. A page whose parent was not created is
not created either: it would land at the top of the space. A page that linked to one created
after it is sent once more, now that the other has an id. Attachments follow the bodies that
name them, and comments come last, because Confluence checks a selection against the page it
has.

### D102

**Nothing is removed from the server without a flag.**

Page and attachment deletions need `--allow-delete`: an accidental `rm -rf` must not delete
a Confluence subtree. Without it they are reported as skipped, since a silent no-op reads as
a success.

### D103

**A dry run shows everything a push would do.**

Attachments and comments run from the same plan a dry run prints, so the two cannot drift
apart. The dry run also names deletions held back, bodies that would be regenerated whole
and formatting that would be lost: what it hides, it promises not to happen.

### D104

**Only `confed instance mv` moves a page to another space.**

With a `parent_id` in another space the server would refuse the update, or move the page and
everything under it out of this space, leaving this workspace tracking pages it no longer
has and the other one unaware of them. Such a page is held back. A parent this workspace
knows is in this space, so only an unknown one costs a request.

### D105

**Links are read against the titles the server has now.**

Storage names a linked page by its current title, which changes on the server before the
base catches up. The conversion context therefore takes titles from the last listing, and
the base's title only for a page the listing lacks.

### D106

**A move is checked first, then made in steps that can be repeated.**

All checks run before anything is written, and all problems are reported together; whether
the server can move pages at all is asked last, so that it hides nothing else. Titles are
checked against the server, as they are unique there and the mirror may lag, and also in the
source space, because a page is renamed there before it moves: the destination would refuse
a duplicate. The steps are the server's move, the destination's state and files, removal
from the source, links, and a closing pull. Each is journaled when done, and a failed one
together with the plan as it then stands. Each first looks at what is already true, so a
resume treats a file already moved as done and keeps what the destination has.

### D107

**The server is asked to move a page once.**

That a move was asked for is saved right after the request, and failing to save it stops the
run: a resume that did not know would ask again. A resume of a move still under way waits
for it.

### D108

**A move is done when the pages say so.**

The root and every page under it are polled until they are in the destination space, by
summary, as reading a subtree of hundreds of pages whole on every poll would be wasteful. If
they are not there in time, or the destination does not list them yet, confed stops for a
resume rather than guess. It never copies and deletes instead, which would lose ids and
history.

### D109

**The local half of a move is worked out before any of it is written.**

All rows are read and every page's place in the destination is known before the first write,
and the rows go in as one transaction. The source may have dropped the pages meanwhile, or
call them deleted, because a pull there after the server's move sees them gone; the server
lists them in the destination, and that decides. Pages neither workspace holds any more are
written by the closing pull, which also renders every moved file again, as links and titles
read differently in another space.

### D110

**A file edited during a move keeps its edit.**

The plan checked that every page was in sync, but a file can be edited at the confirmation
prompt, while waiting for the server or before a resume. Such a page keeps its old base, so
it arrives as modified. Taking the file as the new base would let the closing pull render
the edit away.

### D111

**Aborting a move trusts the server, not the journal.**

A process killed between a request and its record leaves the journal behind the server.
Before undoing anything, an abort asks where the pages are, and refuses if one has moved or
a move was accepted and is unfinished: the pages would land in the destination with no
journal entry left to finish the move. Renames are undone for every page that carries the
title the move gave it, recorded or not. A page with any other title that the journal does
not know as renamed was renamed by somebody else, and is left alone.

### D112

**A link is changed only when that makes it reach its page.**

A link whose page does not exist is left as it is, since rewriting it would only move where
it fails, and so is one that already reaches its page. A link that the server rewrote during
the move to reach nothing is pointed back at the page it reached before. Whether a page
exists in a space this instance does not hold is asked of the server, and only a plain "no"
counts, so that no link is called broken on a guess. A page counts as done only once its
update went through: recorded earlier, a failed update would never be retried.

### D113

**A push lists the attachments of the pages it wrote.**

A push takes the page's new version itself, so a later fetch finds the page current and
would not look for a file somebody else attached. The push reads the list once more; if that
fails, it queues the list for the next fetch, as the push itself went through. A list that
lacks a file this push has just uploaded is behind, not saying that the file is gone.

## The commands

### D114

**A name from the user is checked before it goes into a path.**

A comment id must be digits, because it goes into a URL path as it is and `1/../..` would
name another endpoint. An attachment to remove must be a bare file name, because
`../../notes.txt` or an absolute path would remove a file outside the page's sidecar.

### D115

**A script that asked for JSON always gets JSON.**

A command line clap cannot read is answered with the error envelope when `--json`,
`--select` or `CONFED_JSON` asks for JSON, so a script reading stdout can parse every
failure. Otherwise clap reports it, as it does help and the version.

### D116

**Commands in the middle of a move between spaces say so.**

`status`, `pull` and `push` warn when the workspace, or at an instance root any space, is
part of an unfinished `instance mv`, and name the commands that finish or undo it. Running
them meanwhile is what could strand the move.

### D117

**Every command warns about agent docs of another confed.**

`CLAUDE.md` and `AGENTS.md` describe the confed that wrote them. After an upgrade an agent
would follow obsolete rules, so every command in the workspace says so until `doctor --fix`
or `instance doctor --fix` regenerates them. The commands that write the files themselves do
not.

### D118

**Credentials are read outside the async runtime, and only when needed.**

The OS keyring is a blocking API, so prompts and keyring reads happen before the runtime
starts, in `prepare`. A command that only works on files, prints a URL or queues a draft
never reads the credential, so it works without one and raises no keychain dialog. The TUI
has a synchronous event loop that hands work to a runtime of its own, so it starts before
confed's runtime would.

### D119

**Ctrl-C stops between pages.**

Commands that run the engine's page loops stop at the next page boundary on the first
Ctrl-C, so no page file is out of step with what `.state.db` records for it, and exit with
`Interrupted` and a list of what was done. A second Ctrl-C quits at once, for a command
stuck waiting. A command with no such boundary quits on the first.

### D120

**A secret is not read from a terminal that would echo it.**

When the terminal cannot go into raw mode, confed refuses and points to `--token` and
`CONFED_TOKEN`. Reading it anyway would show the secret to anyone looking and leave it in
the scrollback. From a pipe there is nothing to echo, so it is read as it comes.

### D121

**The changelog is compiled in from a copy inside the crate.**

`confed version --changelog` must work with no file and no network, and a published crate
holds only files from its own directory. `crates/confed-cli/CHANGELOG.md` is therefore a
copy of the repository's, and a test fails when the two differ.

### D122

**A credential goes only to the server it was stored for.**

A base URL from a flag, the environment or the settings that points elsewhere, such as a
staging URL left in the shell, is refused unless a token is given with it: it would
otherwise receive this workspace's credential, and its pages would be taken for this
space's. `config --set base_url` needs `--force` for the same reason. `clone --from` uses a
borrowed credential only with its own server and does not create a session store in the
workspace it borrows from. Without `--from`, a neighbouring workspace is offered only when
it is the only one for that server, and never used unasked.

### D123

**A path is read from the current directory first, then from the root.**

Like git, confed reads a path argument relative to the current directory. One that names
nothing there is tried from the workspace root, which is how confed read every path at
first. A glob is a pattern, not a file, so it is always relative to the current directory. A
path that climbs above the workspace keeps its `..`, for the caller to refuse; it is not
quietly taken back to the root.

### D124

**An answer from the local copy says how old it is.**

`attach --list` and `comment list` answer from the last fetch and say when that was. A stale
listing that reads as the server's would hide changes made there.

### D125

**A staged attachment removal is reported as still on the server.**

`attach --rm` without `--push` removes the file, but a plain `confed push` holds the server
delete back until `--allow-delete`. The text, a warning and `needs` in the JSON all say so,
since a reader of `staged` alone would take it for queued.

### D126

**A `--push` shortcut sends only what it was asked about.**

`rm --push`, `attach --rm --push` and `comment ... --push` limit the push to the named
pages, the one attachment or the comment drafts. An unscoped push would also upload every
other edit and delete every page whose file is missing. Removing an attachment sets
`allow_attachment_delete`, never `allow_delete`, so it cannot delete the page.

### D127

**Deleting is checked and confirmed before anything is removed.**

`rm` resolves and checks every page before it removes the first one, so one that cannot go
stops the lot. confed cannot undo a delete on the server, so `rm --push` asks before it
touches anything; with nobody to ask, only `--yes` confirms.

### D128

**The JSON of `comment reply` and `comment resolve` keeps the old name `result`.**

The outcome of the push is under `push`, as in `comment add`. It is repeated under `result`,
its first name, for scripts that read it there.

### D129

**Items of one command succeed or fail on their own.**

`comment rm` goes on after a comment the server refuses, and reports each one, because
stopping would hide those already deleted; `clone --all` goes on after a space that fails.
Some done and some not is `Partial`; none done is the failure's own exit code.

### D130

**A comment draft is never lost.**

An inline draft is written into the page body as a mark and read back. The sidecar takes it
instead when the mark is not there: a mark holds one line without `--`, and inside a ````
```confluence ```` block it would be content.

### D131

**The credential is checked before anything is written.**

`init` and `clone --all` ask the server who the user is before they create a folder or a
database, so a bad token leaves nothing behind.

### D132

**`doctor` reports the mode of `.session.db` without looking at it.**

The session store enforces mode 0600 whenever it is opened, and `doctor` has opened it by
then.

### D133

**`doctor` exits as other commands do when only the server fails.**

When the server check is the only failure, the exit code is the one any other command gives:
5 when it cannot be reached, 3 when it refuses the credential. Any other failed check gives
1.

### D134

**The move probe runs only on request.**

`--probe-move` asks the server to move a real page under a target that cannot exist. Nothing
moves, but it is a write request, so `whoami` and `doctor` send it only when asked.

### D135

**`and` and `or` do not make a search CQL.**

A query with an operator such as `=` or `~` is passed through as CQL. `a AND b` is taken as
words to look for, because CQL wants a field on each side.

### D136

**A restored version is a change on top of the current base.**

`restore` takes the text and title of the old version and keeps the file's managed block.
The page then shows as modified, is reviewed with `diff`, and is pushed as a new version.

### D137

**One writer at a time in a workspace.**

The commands that fetch, pull, push, restore or create page files hold the workspace's lock,
`new` included, so a pull that runs at the same moment does not find half a page file.

### D138

**The space log is one CQL search.**

`confed log` without a page asks for the pages by modification date and lets the server sort
and limit them. Listing the space instead would take many requests on a large one.

### D139

**A stored version is rendered as the page's file was.**

`diff`, `log --show` and `restore` convert storage with the options of the page's own path,
with people and page links resolved. Anything less renders differently and reports changes
nobody made. For the same reason `diff` skips a file whose hash is the one pull recorded:
rendering the base again can come out differently, for example with other table padding.

### D140

**No page is left out of a tree.**

A page whose parent is not listed, such as a restricted one, is shown at the top, where it
can still be seen. In the navigation of `confed mkdocs` pages in a parent cycle go to the
top too, and recursion stops at a fixed depth.

### D141

**`confed mkdocs` replaces only a `docs/` it made.**

`docs/` is rebuilt from scratch so that deleted pages do not linger. It is removed only when
it holds nothing but symlinks. Otherwise it is a page folder, for a page titled "docs", or
the user's own, and the command refuses.

### D142

**A pull filter never widens or cuts in silence.**

An empty scope means the whole space, so a `--label` or `--cql` that matches nothing stops
the pull; with `--reset` it would discard every local edit. The search asks for one match
more than the limit, so a cut is known and reported.

### D143

**A posted comment is looked up on every page.**

The report after a push describes each new comment from the local state. It may sit on
another page than the one asked about, so every page is searched, and it is not reported
without its kind.

## The instance, space and admin commands

### D144

**"Not found" names the subject that is missing.**

When a group, a membership or a space permission is asked for and the server answers 404,
what is missing may be the user or group rather than the thing in the request path. Where
the command already knows that the group or space exists, the 404 is reported as
`unknown_user` or `unknown_group` (exit 6) with the name as it was typed, not as the
server's own answer. A user who would be removed from a group but is not in it is looked up,
because only the server can say whether nobody has that name.

### D145

**Everybody a change names is checked before anything changes.**

The group whose members are copied is read before the new group is created, the subject of
`perms copy --as` is looked up before anything is granted, and a dry run of `group create`
lists the group's members, which succeeds only if the group exists. A typing mistake then
stops the command with nothing to undo, instead of leaving an empty group or half a grant.

### D146

**One item that fails is the command's failure, several are a partial success.**

A command over several users or subjects carries on past a failure, reports each one in
`errors`, and exits 8 when anything went through. When it was given exactly one and that one
failed, it returns that error itself with its own exit code, so a script sees 6 or 3 rather
than 8.

### D147

**A dry run is refused what the real run would be.**

`--dry-run` sends no write, so refusals that confed can tell without the server are checked
for it explicitly: managing accounts on Cloud, where they belong to the organization, and a
space role for anonymous users. Without that, a dry run would promise a change the real run
then refuses with exit 9.

### D148

**A personal space's key is looked up before it is called invalid.**

A key that starts with `~` can never be created, but it may well exist. `space create` first
asks whether the key is taken, which is the more useful answer (`key_taken`, exit 7), and
reports `invalid_key` (exit 2) only when it is not. Other invalid keys are refused before
any request.

### D149

**`instance create` checks everything before the space exists.**

The key, the name, the folder the clone would go to, the source of `--permissions-from` and
every `--map` are checked before the create request, because a space cannot be un-created by
confed. When the key is taken, the folder of the same name is as a rule that space's own
workspace, so only the taken key is reported.

### D150

**After the space exists, a failure is partial.**

When the clone or the copy of permissions fails after the space was created, the command
exits 8, says that the space exists, and names the command that finishes the job (`confed
instance clone KEY` or `confed admin perms copy`). Running the create again would only fail
with `key_taken`.

### D151

**`--push-first` names a page's folder only when there is one.**

The push is scoped to the pages to move and `<folder>/**` for their children. A scope entry
that matches nothing is refused by the push (exit 6), so a page without a folder of children
must not add one.

### D152

**A move that leaves a broken link exits 8.**

A link that reached a page before the move, reaches nothing after it and could not be
repaired is listed in `links_lost`, with a warning. The pages did move, so it is not a
failure to resume, but exit 0 would hide that something has to be fixed by hand.

### D153

**A space whose push plan was refused stays in the report.**

`instance push` pushes the spaces whose dry run has work and leaves out those whose dry run
was refused. A refused space stays in the output with its errors and counts in the exit
code; otherwise a push that skipped a space would look complete.

### D154

**The credential is verified before anything is written.**

`instance init` and `instance clone` authenticate once before they create a file or folder,
so a rejected token leaves no half-made root or empty workspaces behind.

### D155

**Sharing a credential never changes who a workspace signs in as.**

`adopt --move-credentials` verifies one credential with `whoami` and removes the others.
Before that, every workspace whose own credential would go must be on the same server and,
where both usernames are known, the same account; otherwise nothing is moved, since sharing
would quietly sign that workspace in as somebody else. The dry run reports where each secret
is kept and what would be deleted without reading any secret.

### D156

**A named space is asked for by its key.**

`instance spaces --remote --space KEY` asks for that space alone rather than listing the
site. This finds archived and personal spaces, which a listing leaves out or filters, and
costs one request on a site with thousands of spaces; `--status` is applied to the answer.

### D157

**Cells are padded before they are styled.**

Table columns are padded to terminal cells, so wide characters count as two. Colour codes
take no cells but would be counted, so text is padded first and coloured afterwards.

### D158

**A personal space's folder is named for its owner.**

The folder is `@` and the first of these that is a safe directory name and not another
space's folder: the owner's username, as the server reports it; the id in the key, when it
reads as a name rather than an opaque id; the space's name, which is the owner's display
name (`@Alice-Ng`) and is what remains when a deactivated account cannot be looked up. If
none fits, the folder is `@` and the id. Safe means letters and digits of any script and a
few signs, no leading dot, at most 64 bytes, so the name works on every platform.

### D159

**A workspace that was bound but never fetched is cloned again.**

`instance clone` binds a workspace before it pulls, so an interrupted run leaves one with a
space key and no `last_fetch_at`. That is treated as an unfinished clone and pulled without
`--force`; one that has been fetched is skipped as already cloned.

### D160

**A new workspace gets its own credential when the root shares none.**

If the root keeps no shared session, `instance clone` stores a copy of the credential it
used in each new workspace, in the kind of store it came from. Otherwise the workspace could
not be used on its own. The output suggests `adopt --move-credentials`.

### D161

**A registered space is not pointed at another folder without `--force`.**

`instance add` refuses a space that is already registered in a different folder, because the
folder it has may be the copy that holds unpushed work.

### D162

**`remove --delete-files` never deletes unpushed work or anything outside the root.**

Besides pages with local edits, it refuses when attachments are not pushed, which no page's
state shows, and when an unfinished move names the space, since the move needs the workspace
to be finished or undone. What it deletes must resolve to a directory strictly inside the
root, so a registration that points elsewhere, or at the root itself, deletes nothing.

## The terminal views, and the tests of the binary

### D163

**What can fail or block comes before the screen.**

The TUI checks the workspace, reads the credentials and builds its client before it takes
over the terminal. An error such as "run confed init" is then printed on a normal screen,
and the OS keyring, which blocks, cannot stall the event loop. A client is built only when
the workspace has a stored session, because it would otherwise ask for a token; without one
the TUI opens offline.

### D164

**The terminal is restored on every exit.**

A guard restores the terminal when the TUI ends or fails, and a panic hook does so before a
panic message is printed. Raw mode goes first, so the shell stays usable if a later step
fails. Only a panic of the UI thread restores: a worker's panic leaves the UI drawing, so
its message is kept for the status line instead. The hook is process-wide, so one test
covers both threads.

### D165

**The mouse is not captured.**

Capturing the mouse would take the terminal's own selection and copy away. Copying text from
a page or a diff matters more here than click handling.

### D166

**The diff pane is the diff of the command line.**

The base is rendered to Markdown with the options the working file was rendered with, then
compared line by line, as `confed diff` does. Other options would show differences of
rendering as changes, and the two views would disagree.

### D167

**A fetch, pull or push runs on a thread of its own.**

The sync engine's futures borrow the SQLite connection across awaits, so they are not `Send`
and cannot be spawned on the runtime. The job moves the workspace to a thread, which drives
the runtime through its handle and sends the workspace back at the end.

### D168

**A cancelled job stops between pages.**

Escape asks the engine to stop at the next page boundary, as Ctrl-C does on the command
line. Dropping the future could land between a page's request and its base record, and leave
the page pushed with nothing here knowing it. The stop request is process-wide, so tests
that run jobs take turns, and hold their turn until everything else is dropped.

### D169

**The TUI pushes and pulls the selected page.**

`P` pushes only the highlighted page. An accidental key must not upload the whole space.

### D170

**Test helpers fail with a readable message.**

Helpers in `tests/` return a `Failure`, whose `Debug` output is its message as it is.
`unwrap` prints `Debug`, and a derived one would print a multi-line JSON document as one
escaped string.

### D171

**The tests start confed with an empty environment and a closed stdin.**

A `CONFED_*` variable, a proxy, a keyring session or a colour setting in the developer's
shell must not change what a test exercises, and a variable added to confed later needs no
list here. With stdin closed, a stray prompt fails the test instead of hanging it.

### D172

**The tests have their own JSON Schema checker.**

The published schemas in `docs/reference/json/` use a small part of JSON Schema. A complete
implementation would bring a dependency tree larger than what is tested. Fields a schema
does not know are allowed unless it forbids them, because adding a field to a `result` is
not a breaking change.

### D173

**A mark at a line's start is written one character in.**

An inline comment on the first words of a line is written as `R<!--c ...-->epeated`, because
CommonMark reads a line that starts with `<!--` as an HTML block. A test that looks for the
words has to leave the first letter out.

### D174

**The live tests check the server without confed.**

What is on the Cloud site is read with plain HTTP and the same credentials. If confed did
the reading, a value it both writes and reads back wrongly would pass. "Someone else" acts
through the same client.

### D175

**A live test's space and group are deleted in `Drop`.**

They must go when the test panics too. `Drop` cannot await, and a runtime cannot be started
inside the test's own, so the deletion runs on a new thread with its own runtime.
