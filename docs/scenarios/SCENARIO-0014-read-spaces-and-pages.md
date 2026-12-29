# SCENARIO-0014: Read spaces and pages from Data Center

A pull lists the space and its pages, then reads the pages that changed.

- A space comes back with its key and its numeric id, which Data Center sends as a JSON number.
  An unknown key is "not found", although the server answers it with an empty list.
- Listings are walked by `start` and `limit`: every item exactly once, in order, and an empty
  collection stops the walk at the first request. A caller's limit is passed on.
- A page's parent is its deepest ancestor. Its body, version, labels, author and dates are read.
- A summary is read without the body, so polling a moved subtree does not download it each time.
- Restrictions, allowed operations and archived spaces can be read.
- A CQL search goes through as written; hits lose their highlight marks and gain a browser URL.
