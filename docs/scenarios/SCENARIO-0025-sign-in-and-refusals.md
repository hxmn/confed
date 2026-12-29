# SCENARIO-0025: Sign in to Cloud and be refused

Someone points confed at a Cloud site with an email and an API token, and asks who they are.

- The answer comes from REST v1, with the account id.
- Requests are about 200 ms apart by default, so that a long pull stays under the site's rate limit.
- The client says what Cloud can do: create and resolve inline comments, and ADF.

What goes wrong is told apart, because the fix differs:

- a 401 is a bad credential, and so are the 403 of v1 and the 404 of v2 that Cloud gives a wrong or
  revoked token;
- a 403 with a working token is a missing permission, and a 404 a missing page;
- a 503 is retried and succeeds unnoticed; a 429 that lasts ends as rate-limited after three
  attempts.
