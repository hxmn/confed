# SCENARIO-0012: The credential stays with one server

A link in a server's answer can name any host.

- The credential goes only to the server confed was pointed at. A next-page link to another host is followed on the configured one. A download from another host is fetched without the credential.
- An API call to another host is refused.
