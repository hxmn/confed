# SCENARIO-0013: Sign in to Data Center and be refused

Someone points confed at a Data Center instance served from a context path, with a personal
access token or with a user name and password, and asks who they are.

- Both credentials go out as the right `Authorization` header, and the answer names the person.
- The server's release is read from its applinks manifest, which is public XML.
- The client says what Data Center can do: create and resolve inline comments, but no ADF.

What goes wrong is told apart, because the fix differs:

- a 401 is a bad credential; a 403 is a missing permission, and names the page;
- an HTML sign-in page where JSON was due is named as a web page, not as a parse error;
- a 503 is retried and succeeds unnoticed; a 429 that lasts ends as rate-limited after three
  attempts.
