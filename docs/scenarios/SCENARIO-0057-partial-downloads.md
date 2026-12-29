# SCENARIO-0057: Downloads that stop halfway

A pull dies or fails in the middle of a download.

- The scratch file it leaves in the sidecar (`*.confed-part`, hidden today and bare in older versions) is confed's own: push never offers it, and the next pull of the page removes it.
- A file that will not download is a warning, not the end of the pull, and the next pull asks for it again. A file that never came down does not count as removed by the user.
