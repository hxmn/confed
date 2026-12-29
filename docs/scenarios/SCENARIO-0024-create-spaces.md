# SCENARIO-0024: Create a space on Data Center

Someone creates a space, or asks whether they may.

- The space is posted with a plain description, then read back, since the answer does not name the
  home page.
- A private space goes to an endpoint of its own.
- A taken key and a missing permission are told apart, with the server's words.
- The permission is checked by posting the key `!`, which no server accepts: a refusal of the key
  means the account may create spaces, a 403 that it may not. Nothing is ever created.
- An archived space is found by its key; an unused key finds nothing.
