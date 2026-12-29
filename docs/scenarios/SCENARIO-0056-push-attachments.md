# SCENARIO-0056: Pushing attachments

The user puts files into a page's sidecar, changes them and removes them.

- A new file is uploaded, a changed one becomes a new version of the same attachment, and an unchanged one is not sent again. The files of a new page go up with it. An uploaded file is listed in the frontmatter at once and is not downloaded afterwards.
- Deleting a file deletes the attachment only with `--allow-delete`, or with the narrower option for attachments. Without it the push reports the refused deletion.
- An emptied file does not replace an attachment that has content, unless asked: a copy of a file onto itself once produced one.
- The dry run names the same attachment work as the push. Pushing one named attachment sends nothing else.
