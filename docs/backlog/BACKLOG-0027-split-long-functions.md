# BACKLOG-0027: Split long functions

Area: Conventions.

67 functions are longer than clippy's 100 lines and carry
`#[expect(clippy::too_many_lines, reason = "…")]`. Split the ones whose parts have a name of
their own; `#[expect]` warns once a function no longer needs it.
