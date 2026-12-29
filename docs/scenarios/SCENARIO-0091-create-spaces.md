# SCENARIO-0091: Create a space

Someone creates a space at the root.

- A dry run says what would happen. The real run creates the space, clones it and registers it, so it
  is listed. `--private` and `--no-clone` do what they say, and `space create` only creates.
- A taken key and a missing permission are exit 7, each with its own kind. A bad key or a missing name
  is exit 2 before the server is asked.
- When the clone fails after the create, the result says so and `instance clone` finishes the job.
  Creating again is refused, because the key is now taken.
