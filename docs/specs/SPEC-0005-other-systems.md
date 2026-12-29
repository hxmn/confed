# SPEC-0005: Other systems

What confed works around in operating systems, shells, terminals, SQLite and the crates it
uses. The code links
here, as in `SPEC-0005#s1`. Append new entries at the end and never renumber.

## The converter

### S1

**CommonMark: delimiter runs.**

CommonMark does not open or close emphasis where punctuation is inside the delimiter and a
letter outside (`**Note:**text`), and reads delimiters or backticks that touch as one run
(`**a****b**`). Adjacent emphasis of one kind, which Confluence's editor writes, is
therefore merged. Emphasis that would be refused, and a code span right after another, are
written as inline HTML.

### S2

**CommonMark: adjacent lists fuse.**

Two lists with only a blank line between them are one list when they share a bullet or a
delimiter. Neighbouring lists alternate `-` with `*` and `1.` with `1)`. Deleting the block
between two lists can still fuse them, and then both count as edited.

### S3

**comrak: an escaped box is a task.**

comrak reads `- \[x\] text` as a checked task as well as `- [x] text`. Whether an item is a
task is decided from its source line.

### S4

**CommonMark: the closing sequence of a heading.**

A run of `#` at the end of a heading, after a space, closes the heading and is dropped, so
the last `#` is escaped.

### S5

**CommonMark: a trailing backslash.**

A backslash before a newline is a line break and an escaped backslash is two characters, so
a run of backslashes at the end of a paragraph ends in a break only when it is odd. Trailing
breaks are all removed; one left behind would come back up as a backslash nobody wrote.

## The client contract, and the tests of the core

### S6

**`Url::join` accepts more than slashes.**

The WHATWG URL rules, which the `url` crate follows, treat a backslash as a slash in http
addresses and drop tabs and line breaks. `1001\..\..` and `.<tab>.` climb as `../..` and
`..` do.

### S7

**Windows cannot sync a directory.**

A rename is durable on Unix only after the directory is synced. Windows cannot open a
directory as a file, so the step is left out there.

## Workspace, state and files

### S8

**A child process holds a copy of a file lock until it execs.**

A process spawned on Unix has copies of the parent's descriptors until it calls `exec`, and
with them any `flock` the parent holds, even one the parent has just released. This lasts an
instant, so a lock that is taken is tried a few more times before another confed is blamed,
and lock tests in one process run one at a time. `flock(1)` passes its descriptor to its
child unless it is given `-o`.

### S9

**Inherited output keeps a test run waiting.**

A test harness reads the output of a test process to the end, which comes only when every
process that inherited it has exited. A child that may outlive the test gets null standard
streams.

### S10

**`BEGIN IMMEDIATE` waits for the write lock.**

In SQLite a plain `BEGIN` takes the write lock at the first write, where a concurrent writer
can make it fail. `BEGIN IMMEDIATE` takes it at once and waits up to `busy_timeout`.

### S11

**File names Windows refuses.**

Windows refuses the device names `CON`, `PRN`, `AUX`, `NUL`, `COM1` to `COM9` and `LPT1` to
`LPT9`, whatever their case and with any extension (`CON.txt`), and names that end in a dot
or a space. A name that starts with a dot is hidden on Unix, and confed uses such names for
sidecars.

### S12

**Names that are one file on some systems.**

macOS and Windows file systems ignore case by default, and macOS treats the composed and
decomposed Unicode forms of a name as one. Names are compared in lowercase NFC, so a
workspace works on every system.

### S13

**Keyring calls block on a runtime of their own.**

The Secret Service backend of the `keyring` crate drives its own async runtime and blocks on
it, which panics on a thread that already runs one. confed stores credentials from async
code, so every keyring call runs on a plain thread.

### S14

**One directory has several spellings.**

On macOS `/var` and `/tmp` are symbolic links into `/private`, and on Windows a canonical
path has the prefix `\\?\`. A path that does not exist cannot be canonicalized, so its
existing part is, and the rest is added; compared as typed, it would not be found under a
canonical root.

### S15

**Shells expand `*` and `[`.**

Under zsh an unquoted argument such as `--select spaces.*.result.clean` fails with "no
matches found" before confed starts. Every example in the documentation and the agent files
quotes such a path.

## Fetch, pull, push and moves

### S16

**A rename is one step only within a filesystem.**

`rename` fails across filesystems, so a move between two workspaces falls back to copy and
delete.

### S17

**Not every attachment name can be a file name.**

A server's attachment name becomes a path in the sidecar. It can contain a path separator,
be the name of one of confed's own files, or be one that Windows does not allow; and where
file names ignore case, two attachments can want the same file. Such an attachment is left
out with a warning, since it could be neither downloaded nor, later, safely removed.

## The commands

### S18

**clap: argument ids are shared with global flags, and a command is built lazily.**

An argument with the id of a global flag overwrites it, so the DIRECTORY of `clone` has the
id `target`; `directory` is the id of `-C`. `Command::build` must run before a definition is
read: it propagates global flags to subcommands and resolves how many values each argument
takes.

### S19

**Writing to a closed pipe fails.**

In `confed ... | head` the reader leaves early and the write fails with a broken pipe, on
which `println!` panics. confed ignores the error, and the output simply ends.

### S20

**Copying a file onto itself empties it.**

`std::fs::copy` opens the destination for writing, which truncates it, before it reads the
source. A file already in the sidecar is attached as it is.

### S21

**Reading the OS keyring can open a dialog.**

macOS may ask for the keychain password when a program reads an item. Without a terminal
nobody is there to answer, so a borrowed credential in the keyring is refused with a way
around it.

### S22

**MkDocs: `docs_dir`, hidden files and section pages.**

MkDocs refuses a `docs_dir` that is not below its configuration file, so `docs/` holds
symlinks to the pages. It excludes dot-paths by default, which would drop the attachments;
that default is a gitignore-style pattern, so `exclude_docs` negates it and then excludes
confed's own sidecar files again. With `navigation.indexes` the first page listed in a
section is its landing page, which is how a parent page and its folder become one entry.

## The terminal views, and the tests of the binary

### S23

**Windows reports the release of a key.**

On Windows crossterm delivers an event for the release of a key as well as for the press.
Handling both would act twice on every key.

### S24

**Windows needs SYSTEMROOT for sockets.**

A process started on Windows without `SYSTEMROOT` in its environment cannot open a socket.
An otherwise empty environment has to keep it.
