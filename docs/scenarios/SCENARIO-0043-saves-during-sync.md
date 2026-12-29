# SCENARIO-0043: Saving a file while a sync runs

An editor saves a page file while a push or a pull is working on it.

- A push keeps the newer text, updates only the managed block, and leaves the page modified.
- A pull does not overwrite a file saved after the scan. It leaves the file as it is and warns.
