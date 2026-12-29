# SCENARIO-0022: Manage users and groups on Data Center

An administrator looks up people, creates and deletes users, and changes groups.

- People are found by name, with the userkey a mention needs, also on a server without a user
  search endpoint.
- A user is created with the documented body, and the answer's userkey is kept. Deleting one is a
  background task, followed to its end.
- A group is created with its entity type, without which the server refuses it. Members are added
  and removed by names encoded into the path.
- Members of a group that does not exist are "not found"; an empty group has none.
- An operation newer than the server is refused before anything is sent, with the release it needs:
  8.4 for users and groups, 9.1 for space permissions.
