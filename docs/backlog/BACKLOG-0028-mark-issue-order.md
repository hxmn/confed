# BACKLOG-0028: Mark issues on one line come in random order

Area: Comments.

`marks::strip` in `confed-converter` collects the marks left open in a `HashMap` and reports
them in its order, so two issues on the same line can swap places from one run to the next.
Sort them by where they are in the body.
