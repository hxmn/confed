# SCENARIO-0020: Read a page's history on Data Center

Someone lists the versions of a page and opens an old one.

- Versions come newest first, with their author; an empty message counts as none. An old version
  is read with its own body.
- Where the server has no version listing, as 9.5.4, the experimental one is used. Where that is
  missing too, versions are read one by one, back from the current one, up to the limit.
- A page that does not exist is "not found", and not mistaken for a missing endpoint.
