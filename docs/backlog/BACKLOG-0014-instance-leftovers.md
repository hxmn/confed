# BACKLOG-0014: Instance leftovers

Area: Instance roots.

INST-5 leftovers: an interrupted `instance mv --json` prints no envelope; `instance
resume -q` is not quiet; role grants have no `held` read-back; `instance doctor`
contradicts its own journal check during an unfinished move; `doctor` and `config
--list` misreport a workspace that uses the root's credential; `doctor --fix` of a rules
copy reports the detail from before the fix.
