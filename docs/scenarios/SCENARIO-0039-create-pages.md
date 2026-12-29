# SCENARIO-0039: Creating pages from local files

The user adds a Markdown file and pushes it.

- The page is created under the page its directory belongs to, and the file gains its managed block. A child waits when its parent could not be created. A title already taken in the space is refused by the server and reported.
- When the server took the create and its answer was lost (a gateway timeout, or confed killed before the id reached the file), the next push finds that page instead of making a second one. An edit made in between goes up with the next push. Somebody else's page with the same title is not taken for ours.
- Two new pages that link to each other both end up with page links. A relative `.md` link to nothing is a warning, in the dry run too, naming the file and the link.
- Cloud names authors by account id; the file and the comment marks show the person's name, for what a push creates as for what a pull brings in.
