# SCENARIO-0011: Time limits for calls and transfers

The user downloads and uploads attachments over a slow line.

- An API call is limited as a whole. A transfer is limited only by silence, so one that takes longer than an API call may is not cut off.
- A download whose server stops answering fails after the stall limit and leaves no partial file behind.
- An upload that the server has whole and never answers fails once. It is not sent again, because the server may have stored it.
