# SCENARIO-0010: Retrying requests that failed

confed talks to Confluence through a gateway that sometimes fails or limits the request rate.

- A gateway's 502 to 504 can arrive after Confluence took the request. A read is sent again. A create is not: a second one would make a second page.
- A 429 means that nothing was done, so even a create is sent again.
- A delete that is sent again after a gateway error and finds the page gone has succeeded: the first attempt reached Confluence. A 404 on the first attempt is still a 404.
- When nothing answers at all, the error names the cause in its message and keeps the underlying error as its source.
