# SCENARIO-0035: Adopting files and state after a rebuild

The user works in a workspace whose `.state.db` is missing or behind: a fresh git clone, an interrupted fetch, or files written by an older confed.

- A file that names a page confed has no record of is taken back on the version it names. An edit in it stays a local change; nothing is overwritten. A file whose version cannot be read back is left alone and reported; `--force` takes the server's copy.
- After a rebuild, `status` lists a page once, as the file that is there. A page fetched but not yet written is listed under the path pull will give it.
- A `page_id` edited by hand is tampering, not a deletion: `push --allow-delete` does not take the real page down.
- An interrupted fetch resumes with what is still owed. A page whose body never arrived is not written as an empty file.
- Pages rendered by an older converter are rendered again by pull, once, and never over a local edit. Rendering the base gives exactly the file on disk: `diff` and the block patcher compare the two, so an option passed on one side only would show up as a change nobody made.
