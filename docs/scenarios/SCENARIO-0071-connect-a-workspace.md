# SCENARIO-0071: Connect a workspace

Someone runs `confed init` against a Data Center site, with a token on the command line or in the
environment, and later commands use what it stored.

- `init` creates the workspace, its agent files and a `.gitignore` that covers the state and the
  credentials. The token is never printed, `.session.db` is private to its owner, and a server on
  this machine brings no warning about plain HTTP.
- The stored token goes only to the server it was stored for. Another base URL needs a token of its
  own.
- A missing value fails with exit 2 instead of waiting for input, a rejected token with exit 3 and no
  workspace left behind, and a command outside a workspace with exit 7 and how to fix it. A workspace
  that is there but will not open says why, so nobody is sent to `init`.
- `config --no-keychain` and `--force-keychain` move the credential between the database and the
  keychain. Doing it twice is no error, and outside a workspace it says that it needs one.
