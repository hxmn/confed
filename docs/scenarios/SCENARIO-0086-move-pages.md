# SCENARIO-0086: Move a page tree to another space

Someone moves a page and everything under it to another space of the root.

```text
DOCS  Team Handbook (home)      ENG  Engineering Home (home)
        Onboarding                     Runbooks -> DOCS:Week One
          Week One
        Policies -> Onboarding
OPS   Operations (home)
```

- Afterwards the pages are in the other space with their ids, their files followed, the links to them
  still point at them, and both workspaces are clean. A run that cannot ask needs `--yes`.
- A dry run writes nothing, for a page that was never pushed too, and refuses `--push-first`.
  `--push-first` pushes the page and what is under it, also when nothing is.
- The home page, a tree with unpushed edits, a title the destination has, a workspace that is locked or
  will not open, and bad arguments are refused before any write, with the reason.
- `--before` and `--after` alone say where to. `confed mv` and `push` point at `instance mv` when the
  destination is another space.
