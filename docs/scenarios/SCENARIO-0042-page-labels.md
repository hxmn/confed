# SCENARIO-0042: Page labels

The user changes the labels in a page's frontmatter, or somebody changes them in the browser.

- Labels sync in both directions. A label change leaves the page's version alone: a push saves no version and reports no body change, and a pull that names the page (or `--force`, `--reset`) reads the labels again.
- The Cloud page listing carries no labels; that is not a page without labels. A change of case is no change, since the server stores labels in lowercase.
- A label with a space is refused before anything is sent, naming the label and the file: Cloud would split it in two.
- When the body update succeeds and the labels fail, the base follows the page to its new version and the labels are still owed.
