# SCENARIO-0023: See and change who may use a Data Center space

An administrator lists the permissions of a space, then grants and revokes some.

- The list names groups, people and anonymous access. A 9.1 server gives a person only by userkey:
  confed looks each one up once, to show a name.
- A grant to a person goes to their userkey, whatever name they were given by, and holds all its
  operations in one request. Anonymous access is revoked at its own address.
