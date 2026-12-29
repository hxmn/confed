# SCENARIO-0031: Manage groups and space access on Cloud

An administrator changes groups, and who may use a space.

- A group is given by name and changed by id; a similar name is not taken for it, and an unknown one
  is "not found".
- Whether a site grants permissions or assigns space roles is asked of the site. One that does not
  know the question grants permissions.
- A grant is one request per operation.
- A revoke deletes only what it names. When one of the permissions is not there, nothing is deleted.
- A role is assigned with a list of one entry, and taken away by the same entry without a role.
- Users are not Confluence's to create on Cloud: confed says so, and points to admin.atlassian.com.
