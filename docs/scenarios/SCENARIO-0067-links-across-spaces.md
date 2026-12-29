# SCENARIO-0067: Page links after a space move

Pages that link to each other end up in different spaces.

- Every link that resolved before the move resolves after it, there and back again: plain links, links with a space key, and links inside macros. A link that the server fixed itself is left alone. Data Center 9.5.4 fixes them in place, without a new version, and the files get that text too.
- The server can break a link: a moved page's link to a page left behind was once given the destination's key. confed repairs it, and the check after the move counts the links.
- A link that reached nothing before the move is left alone.
- In the files, a link to a page in the same space is relative, also when the move renamed the page.
