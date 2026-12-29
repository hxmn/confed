# SCENARIO-0095: Manage users, groups and permissions

An administrator runs `confed admin` against one site, with no workspace.

- Groups are created, filled and deleted, and a dry run sends nothing. An unknown operation is refused
  before anything is sent; an unknown user or group is exit 6 with its kind.
- The members read back after a change are the group after it: a listing that trails the change is read
  again until it shows it. Adding several users reports the ones that failed.
- A new user needs a password or `--notify`, and the password is never logged. Without a terminal a
  delete goes ahead.
- A role on Data Center is exit 9. On Cloud, accounts belong to the organization, so a change to a user
  is exit 9 in a dry run too.
