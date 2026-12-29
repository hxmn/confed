# SCENARIO-0029: Download and upload files on Cloud

A pull downloads the files of a page and a push uploads changed ones.

- Attachments are listed through v2. Their download links leave out `/wiki`, and are followed all
  the same, byte for byte.
- An upload goes through v1, as a multipart form whose `file` part has its media type. Without one
  Cloud stores a first upload as `application/octet-stream`, and refuses a new version with 415.
- A new version goes to the attachment's own `data` address.
- An attachment without a download link fails before any request is sent.
