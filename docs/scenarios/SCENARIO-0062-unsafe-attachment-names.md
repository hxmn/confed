# SCENARIO-0062: Attachment names that are not safe file names

A page has attachments whose names would be a problem as paths.

- A name that would leave the sidecar, or land on one of confed's own files in it, is not written.
- An older workspace may already hold such an entry. It is dropped without removing what the name points at, even when the pull discards local changes.
- A name that starts with a dot is a file like any other: it is pulled, and nothing is left to push.
