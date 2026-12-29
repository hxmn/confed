# SCENARIO-0077: Keep page comments in step

Someone edits a page comment in the web UI, and someone replies and resolves from the command line.

- The edited comment is pulled although its page did not change. When nothing changed, only the search
  is asked, not each page's comments. Naming the page, or asking for its comments, always reads them.
- When the search for changed comments fails, there is a warning, not silence.
- A resolve queued before a reply is still queued after it. A reply the server refuses is exit 8, with
  the reason, and stays queued.
