# SCENARIO-0046: Resetting to the server's copy

The user runs `pull --reset`.

- Every tracked page goes back to what the server has, whatever state it was in: edited, deleted or renamed here. Comment drafts are discarded, also on a page that has no comments.
- An attachment changed or deleted here is restored; one that already matches the server is not downloaded.
- A file that exists only here is not a tracked page and stays, as with `git reset --hard` and `git clean`. A dry run reports what would be discarded and writes nothing.
