# SCENARIO-0016: Move pages on Data Center

Someone moves a page within its space, or to another space.

- Under a new parent in the same space, a move is an update with new ancestors and a version bump.
- Next to a sibling, or into another space, the REST move endpoint is used where there is one.
  A refusal keeps its meaning: forbidden, not found or conflict.
- Where there is none, the move goes through the web UI's own action, sent as a 9.5 browser sends
  it: the new parent by title, `mode=ASYNC`, and the token and cookie of a session opened by
  viewing the page.
- That action answers with a background task, which is followed to its end. A task that fails is
  an error with the server's reason.
- An action that refuses even the session's token is "unsupported" and names the XSRF check. One
  that redirects to the login page is an authentication failure, and a missing one "unsupported".

Before a move, confed asks which of these the server has. The question must not be able to move
anything: it is always about page 0, which does not exist. The four answers are the REST endpoint,
the web action, a web action that refuses scripts, and neither.
