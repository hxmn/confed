# SCENARIO-0021: Download and upload files on Data Center

A pull downloads the files of a page and a push uploads changed ones.

- Attachments are listed with their type and version, and downloaded byte for byte, into a folder
  that is made when needed.
- An upload is a multipart form with a `file` part, marked as a minor edit, and carries the header
  that lets a script past the XSRF check. The new version is read from the answer.
- An attachment without a download link fails before any request is sent.
