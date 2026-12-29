# SCENARIO-0079: Take the agents' rules from a page

Someone names a page of the space as the rules for AI agents.

- With `rules_page_id` set, the page's content heads both `CLAUDE.md` and `AGENTS.md`, and unsetting
  it takes it out. Nothing is sent. A path names the page as well as its id does.
- The rules are the page as last synced: a pull that brings a new version rewrites them and says so,
  because an agent already at work has the old ones. An unpushed edit is not a rule yet.
- `doctor` finds a hand edit of the copy, and `--fix` puts the page's text back.
- The page must be one the workspace knows. One that is fetched but not pulled will do; its rules
  arrive with the pull.
- Without an id, the setting opens a picker. A script has no terminal for it and is told to pass the
  id.
