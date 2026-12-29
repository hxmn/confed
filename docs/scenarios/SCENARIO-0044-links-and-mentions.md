# SCENARIO-0044: Page links and mentions

The user reads and edits pages that link to other pages and mention people.

- A page link becomes a relative `.md` link, also to a page not pulled yet, and goes back as a page link by title. Data Center resolves links by title only, and Cloud drops the id of a link written by id, leaving a link to nothing. The title sent is the server's, not the sanitized file name.
- A mention shows the person's name, linked to their profile, and goes back as a mention. Data Center profiles are found by username, not by the id in the mention. A person confed cannot resolve keeps the original markup, and the next pull after the lookup works shows the name.
