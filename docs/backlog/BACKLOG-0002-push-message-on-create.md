# BACKLOG-0002: Push message on create

Area: Sync and content.

**L3:** `push -m` is not recorded on the first version of a page it creates, on either
flavor. A fix was reverted (77f70c0): Cloud's v2 create accepts the message and drops it.
