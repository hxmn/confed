# Terms

One thing, one name ([CONVENTIONS](CONVENTIONS.md), rule 1). Add a term here before using it
in code or docs.

| Term | Meaning |
|---|---|
| **workspace** | A directory bound to one space, or part of one, holding its pages and confed's state |
| **instance** | One Confluence server or Cloud site |
| **instance root** | A directory that groups the workspaces of one instance |
| **member** | A workspace registered in an instance root |
| **flavor** | Which Confluence an instance runs: Cloud or Data Center |
| **Data Center** | The self-hosted Confluence product |
| **space** | A Confluence space, named by its key |
| **scope** | The pages a command acts on, or the part of a space a workspace is bound to |
| **page** | A Confluence page, identified by its page id, never by its file name |
| **page version** | One entry of a page's history on the server |
| **base** | The last state of a page that confed and the server agreed on |
| **local** | The page's file in the working tree |
| **remote** | The page as the last fetch saw it on the server |
| **behind** | The remote is ahead of the base, with no local edits |
| **diverged** | Both the local and the remote moved past the base |
| **conflicted** | A merge left conflict markers in the file |
| **storage** | Confluence's XHTML-based body format |
| **CDATA** | An XML section whose text is not markup; storage keeps macro bodies in it |
| **block** | One top-level element of a page body, the unit an edit regenerates |
| **block map** | Which bytes of storage each Markdown block came from |
| **preserved block** | Storage kept verbatim in a `confluence` fence, since Markdown cannot express it |
| **gap** | The bytes between two blocks, owned by neither |
| **slug** | The file name derived from a page title |
| **sidecar** | A page's hidden directory: its attachments, `comments.md` and markup copy |
| **managed block** | The `confed:` part of the frontmatter, which only confed writes |
| **thread** | An inline or footer comment with its replies |
| **anchor** | The text an inline comment is attached to, with its surroundings |
| **marker** | The element in storage that ties an inline comment to its text |
| **mark** | The HTML comment that shows a marker in the Markdown file |
| **draft** | A comment written locally and not posted yet |
| **orphaned** | Said of a comment whose anchor is no longer on the page |
| **journal** | The record of a move between spaces that lets it be resumed |
| **contract** | The generated `CLAUDE.md` and `AGENTS.md` of a workspace |
| **page state** | How base, local and remote relate: `unchanged`, `modified`, `behind`, `diverged` and so on |
| **page standing** | One page's state with what led to it: versions, changed fields, a moved file (`PageStanding`) |
| **page status** | What Confluence says of a page: current, archived, draft, trashed (`PageStatus`) |
| **placement** | The path a page's file gets from its title and its ancestors |
| **refiled** | Said of a page whose file changed path in its workspace, because its title or parent changed |
| **move** | Taking pages to another space on the server, and their files with them |
| **step** | One finished stage of a move, as the journal records it |
| **blocker** | Something that stops a move before anything is written |
| **tampering** | A managed block changed by hand |
| **page store** | `.pages.db`, the cache of page versions already downloaded |
| **session** | The server and credential a workspace uses: `.session.db` or the OS keyring |
| **rules** | The Confluence page copied to the top of the contract |
| **span** | A half-open range: of bytes in storage, of lines in Markdown |
| **patching** | Writing a page back with only its edited blocks regenerated |
| **loss** | Something an edited block had in storage that its Markdown cannot carry back |
| **corpus** | The storage documents the converter is tested with, each a **fixture** |
| **re-anchoring** | Finding an anchor again after the page around it changed |
| **content activity** | Comment or attachment changes found by searching, since they leave the page's version alone |
| **capabilities** | What a server can do, so an unsupported action fails before a request |
| **principal** | A user or group a permission can be granted to |
| **refusal** | A "no" confed names in `errors[].kind`, such as `key_taken` |
| **fan-out** | Running one command in every member |
| **envelope** | The versioned JSON object every command prints with `--json` |
| **hint** | The next step an error suggests |
