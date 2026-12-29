# SCENARIO-0087: Finish or discard a stopped move

A move stops part-way, because the server fails after the pages moved or refuses the move.

- After a failure the move is exit 7 with the way to finish it. Every command keeps working and says
  what is unfinished. Resuming comes to the same end as an uninterrupted move; aborting is too late.
- After a refusal nothing changed. The journal lists the move, and it can be aborted, with `--yes`
  because it is unfinished. A plan written by a newer confed is refused.
