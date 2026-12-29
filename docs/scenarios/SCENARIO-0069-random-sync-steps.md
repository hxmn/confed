# SCENARIO-0069: Random sequences of sync steps

A property test runs random sequences of local edits, remote edits, pulls, pushes and conflict resolutions on three pages, against Cloud and Data Center. After every step this must hold:

- After a pull, a page that reads as unchanged is based on the server's current version, and its file is the rendering of that version.
- No body on the server ever has conflict markers in it.
- The base of every page is a version the server has, exactly as the server has it: the base advances only to a state the server confirmed.
