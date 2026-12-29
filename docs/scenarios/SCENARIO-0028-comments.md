# SCENARIO-0028: Comment on Cloud

Someone reads the comments of a page, replies, comments on selected text, resolves and deletes.

- Footer and inline comments are listed together. Cloud lists only the top of each thread, so the
  replies are read from each comment, footer replies to any depth.
- A reply names its parent and nothing else: Cloud refuses one that also names the page. A reply in
  an inline thread goes to the inline API.
- An inline comment sends the selected text and which occurrence of it is meant. Non-breaking spaces
  go as plain ones, or Cloud would not find the text. When it still does not, the error quotes the
  text and names the page.
- Inline and footer comments can both be resolved: one the inline route does not know is resolved
  through the footer route.
- Deleting a comment deletes its replies first, since Cloud would leave them behind.
