# ADR-0005: Comment primary mechanism: sidecar file (recommended) with CLI as accessor, vs CLI-primary with sidecar as read-only view

Status: accepted. Was Q5 of design 05.

Sidecar-primary keeps everything
offline-first and agent-editable with plain file tools; the CLI guarantees well-formed
edits. Justification in design 02 §5.
*Decided as recommended, then amended:* the sidecar holds threads, replies and resolves;
since [design 06](../design/06-inline-comment-marks.md) new inline comments are written as marks
in the page body by default (`comment add --sidecar` opts out), and `comment edit`/`rm`
act on the server at once.
