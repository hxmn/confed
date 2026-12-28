# ADR-0012: Cloud credentials: classic API tokens only

Status: accepted. Was Q12 of design 05.

*Decided 2026-12-01* (#112).
Atlassian now also issues scoped API tokens, which work only through its gateway,
`https://api.atlassian.com/ex/confluence/<cloud id>/wiki`, and OAuth 2.0 (3LO), which needs
an app registered with Atlassian, a browser round trip and refresh tokens. confed supports
neither: a classic token covers every use, and the docs say how to make one and what a
scoped token does instead (exit 3). Scoped tokens are the likelier to be wanted — an
organisation may forbid classic ones — and would need the cloud id looked up
(`<site>/_edge/tenant_info`), the gateway as the base for every request, web links still
built from the site's address, and the scopes confed needs listed; that is its own feature,
taken up when someone asks for it. OAuth stays out of scope for a command-line tool.
