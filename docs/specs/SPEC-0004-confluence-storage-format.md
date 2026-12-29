# SPEC-0004: Confluence storage format

What the storage format and the editors that write it do beyond the documented elements.
[format.md](../format.md) says how each element looks in Markdown. The code links
here, as in `SPEC-0004#s1`. Append new entries at the end and never renumber.
Supersedes [SPEC-0001](SPEC-0001-confluence-server-behaviour.md), with its two neighbours.

## The converter

### S1

**Storage is not a well-formed XML document.**

A body is a fragment with no root element. It uses the `ac:` and `ri:` prefixes without
declaring them and HTML entities no DTD defines, and pages imported from elsewhere hold bare
void elements (`<br>`). The parser accepts all of these. So does the check before an upload,
or no edit to such a page could be pushed. Only unprefixed names are void: `ac:link` is a
container.

### S2

**Cloud wraps a page in a layout.**

The whole body of a page with any layout section is inside one `ac:layout`. The contents of
a section of one column are read as top-level blocks, with the layout's tags left between
them; a section of several columns is one preserved block.

### S3

**Cloud emoji.**

Cloud writes every emoji as an `ac:emoticon` whose `ac:name` is often the placeholder
`blue-star`. The emoji is in `ac:emoji-fallback`, or in the code points of `ac:emoji-id`. An
Atlassian emoji's fallback is its short name, so it is known by `ac:name`, as an emoticon of
Data Center or an older editor is. A custom emoji has no character at all.

### S4

**Parameters and ids the Cloud editor adds.**

The Cloud editor puts a `containerLevel` parameter on every panel; it is layout, kept
through an edit and not shown. Tasks carry `ac:task-id` and `ac:task-uuid`. Cloud does not
give a task sent without them a new id, and its task reports lose track of the task, so an
edited task keeps them.

### S5

**Numbered table rows.**

A Cloud table with numbered rows starts each row with a cell of class `numberingColumn` that
holds the number. It is presentation, not a column.

### S6

**Smart links.**

A smart link (an inline card, a block card, an embed) is an `<a>` with
`data-card-appearance`.

### S7

**Comment markers nest and stay in their block.**

An `ac:inline-comment-marker` must nest with the elements around it and never crosses a
block. One comment over several elements is several markers with the same `ac:ref`;
Confluence splits them so itself.

### S8

**Page links resolve by title.**

Data Center resolves a page link by `ri:content-title` only, and Cloud drops the id of a
link written by `ri:content-id`, which leaves a link to nothing. Links are written by title,
with `ri:space-key` only for another space, and by id only when the title is not known.

### S9

**Control characters are refused.**

XML 1.0 has no place for most control characters. Confluence refuses a body that holds one
as a whole, and names no line.

## Fetch, pull, push and moves

### S10

**A link by title means the space of the page it is in.**

`ri:page` with `ri:content-title` and no `ri:space-key` is looked up in the page's own
space. Moving a page therefore breaks such links to it from the space it left, and its own
links to pages that stayed there.

### S11

**Markup inside CDATA and comments is text.**

`<ri:page` in a CDATA section is usually a code sample showing how a link is stored, and
must stay byte for byte.

## The commands

### S12

**Storage format is not HTML.**

To an HTML parser the CDATA of a code macro is a bogus comment that ends at the first `>`,
and the code after it is live markup. An HTML export is therefore rendered from the page's
Markdown.

### S13

**A deleted comment can leave its marker behind.**

The page can keep an `ac:inline-comment-marker` that no comment claims. It is harmless but
piles up unseen, so `doctor` lists the pages that have them.

### S14

**The title is not part of the body.**

Confluence shows the title above the body. A new page file starts empty, since a heading
that repeats the title would show it twice.
