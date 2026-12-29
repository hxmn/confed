# SCENARIO-0019: Notice new comments and files on Data Center

A sync wants to know which pages got a comment or a file since the last one. Comments and
attachments have versions of their own: adding or editing one leaves the page's version alone, so
the page listing cannot show it. A CQL search over the space is asked instead.

- Each page is named once, however many hits it has.
- Hits on blog posts are left out, and so are hits of a type that was not asked for, from a server
  that ignored the `type` clause.
- A hit that does not say where it belongs is looked up. One deleted in the meantime is skipped; one
  the server knows but cannot place means that any page may have changed.
- More hits than can be listed also means that any page may have changed.
- A search that fails is an error, never "nothing changed".
