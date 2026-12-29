//! Storage format → Markdown, plus the block map that makes push non-destructive.
//!
//! Every top-level storage block produces a contiguous run of Markdown lines and
//! a `BlockEntry` tying the two together. Blocks are separated by exactly one
//! blank line, and the line range recorded for a block runs from its first line
//! up to the first line of the next block — the same convention
//! [`crate::mdblock::split_blocks`] uses when it re-splits the Markdown on push.
//! Those two agreeing is what makes an untouched block recognisable later.

use std::collections::{HashMap, HashSet};

use crate::blockmap::{hash_text, BlockEntry, BlockKind, BlockMap};
use crate::dom::{self, Element, Node};
use crate::error::ConvertResult;
use crate::macros::{self, TOC_MARKER};
use crate::marks::{self, MarkId, Sentinel};
use crate::storage_parse::StorageDoc;
use crate::{ConvertOptions, Converted, InlineMark};

pub fn render(doc: &StorageDoc, storage: &str, opts: &ConvertOptions) -> ConvertResult<Converted> {
    let nodes = dom::parse_fragment(storage)?;
    let by_start: HashMap<usize, &Node> = crate::storage_parse::block_nodes(&nodes)
        .into_iter()
        .map(|n| (n.span().0, n))
        .collect();

    let mut r = Renderer {
        opts,
        last_bullet: None,
        keep_verbatim: false,
        mark_mode: false,
        sentinels: Vec::new(),
        previewed: HashSet::new(),
        next_char: None,
    };

    // Render first, assemble second: a block that renders to nothing is dropped
    // from the map entirely and its bytes become part of the inter-block gap,
    // which the patcher re-emits verbatim. That keeps the `<p></p>` spacer
    // paragraphs Confluence emits constantly out of the Markdown without ever
    // losing them.
    let mut rendered: Vec<(BlockKind, (usize, usize), String, String)> = Vec::new();
    for block in &doc.blocks {
        let raw = &storage[block.span.0..block.span.1];
        r.keep_verbatim = false;
        let bullet_before = r.last_bullet;
        let mut text = match by_start.get(&block.span.0) {
            Some(node) => r.render_top(node, block.kind, raw),
            None => preserved_fence(raw),
        };
        // A mention confed could not resolve would render as a link to the
        // wrong profile. Keeping the block verbatim is both honest and lossless,
        // and it heals itself on the next pull that can resolve the person.
        let kind = if r.keep_verbatim && block.kind != BlockKind::Preserved {
            text = preserved_fence(raw);
            BlockKind::Preserved
        } else {
            block.kind
        };
        let text = text.trim_matches('\n').to_string();
        if text.trim().is_empty() {
            // Dropped into the gap, so the blocks either side of it meet in
            // the Markdown: a list after it must still differ from the list
            // before it, or the two fuse.
            r.last_bullet = bullet_before;
            continue;
        }
        // Inline comment marks are placed by a second render that drops a
        // sentinel wherever a marker opens or closes, mapped back onto the
        // canonical text so the block reads — and hashes — exactly as it would
        // without them.
        let has_marks = kind != BlockKind::Preserved
            && !opts.inline_marks.is_empty()
            && raw.contains("inline-comment-marker");
        let marked = match by_start.get(&block.span.0) {
            Some(node) if has_marks => {
                r.last_bullet = bullet_before;
                r.keep_verbatim = false;
                r.mark_mode = true;
                r.sentinels.clear();
                let with = r.render_top(node, block.kind, raw);
                r.mark_mode = false;
                let placed = marks::place(&text, with.trim_matches('\n'), &r.sentinels);
                r.sentinels.clear();
                placed
            }
            _ => text.clone(),
        };
        rendered.push((kind, block.span, marked, text));
    }

    let mut markdown = String::new();
    let mut blocks = Vec::with_capacity(rendered.len());
    let mut line = 0usize;
    let total = rendered.len();
    for (i, (kind, span, text, canonical)) in rendered.into_iter().enumerate() {
        let start_line = line;
        markdown.push_str(&text);
        markdown.push('\n');
        line += text.matches('\n').count() + 1;
        if i + 1 < total {
            markdown.push('\n');
            line += 1;
        }
        blocks.push(BlockEntry {
            kind,
            storage_span: span,
            md_span: (start_line, line),
            hash: hash_text(&canonical),
        });
    }

    Ok(Converted {
        markdown,
        block_map: BlockMap { blocks },
    })
}

struct Renderer<'a> {
    opts: &'a ConvertOptions,
    /// Set while rendering a block that has something no Markdown spelling
    /// carries back — a mention or a page link confed cannot resolve, a status
    /// lozenge — so the block is kept as a `confluence` fence instead.
    keep_verbatim: bool,
    /// True during the second render of a commented block, when inline comment
    /// markers emit sentinel characters instead of nothing.
    mark_mode: bool,
    /// What each sentinel character stands for, by index.
    sentinels: Vec<Sentinel>,
    /// The first character of the node after the one being rendered inline.
    next_char: Option<char>,
    /// Comment ids whose preview has been written once already; a comment split
    /// across blocks shows its preview on the first fragment only.
    previewed: HashSet<String>,
    /// The bullet character used by the previous top-level list, if any.
    ///
    /// Two lists separated by a blank line merge into a *single* CommonMark list
    /// when they share a bullet character, which would fuse two storage blocks
    /// into one Markdown block and break the block map. Alternating the marker
    /// keeps them distinct.
    last_bullet: Option<char>,
}

impl Renderer<'_> {
    fn render_top(&mut self, node: &Node, kind: BlockKind, raw: &str) -> String {
        if kind == BlockKind::Preserved {
            self.last_bullet = None;
            return preserved_fence(raw);
        }
        let el = match node {
            Node::Element(el) => el,
            Node::Text(c) => {
                self.last_bullet = None;
                return escape_line_starts(&escape_md(&collapse_ws(&dom::unescape(&c.raw))));
            }
            Node::CData(c) => {
                self.last_bullet = None;
                return escape_line_starts(&escape_md(&collapse_ws(&c.raw)));
            }
            _ => {
                self.last_bullet = None;
                return preserved_fence(raw);
            }
        };

        match kind {
            BlockKind::List => {
                let ordered = el.local() == "ol";
                let bullet = if ordered {
                    '1'
                } else if self.last_bullet == Some('-') {
                    '*'
                } else {
                    '-'
                };
                // Ordered lists alternate their delimiter instead: `1.` after
                // `1)`, `1)` after `1.`. Remembered as the delimiter itself, so a
                // third list does not repeat the second's and fuse with it.
                let delim = if ordered && self.last_bullet == Some('.') {
                    ')'
                } else {
                    '.'
                };
                self.last_bullet = Some(if ordered { delim } else { bullet });
                self.render_list(el, bullet, delim)
            }
            BlockKind::TaskList => {
                let bullet = if self.last_bullet == Some('-') {
                    '*'
                } else {
                    '-'
                };
                self.last_bullet = Some(bullet);
                self.render_task_list(el, bullet)
            }
            _ => {
                self.last_bullet = None;
                self.render_element(el, raw)
            }
        }
    }

    /// Render one block-level element (lists go through `render_top`, which owns
    /// the bullet-alternation state).
    fn render_element(&mut self, el: &Element, raw: &str) -> String {
        if let Some(name) = macros::macro_name(el) {
            return self.render_macro(el, name, raw);
        }
        match el.local() {
            "p" => self.render_paragraph(el),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = el.local()[1..].parse::<usize>().unwrap_or(1);
                let text = self.inline(&el.children);
                let text = text.trim();
                if text.is_empty() {
                    String::new()
                } else {
                    let mut line = heading_line(text);
                    // A trailing ` #` is a heading's optional closing sequence
                    // to CommonMark, and would vanish on the way back: the
                    // last `#` is escaped so it stays text.
                    let hashes = line.len() - line.trim_end_matches('#').len();
                    let before = line[..line.len() - hashes].chars().last();
                    if hashes > 0 && before.is_none_or(char::is_whitespace) {
                        line.insert(line.len() - 1, '\\');
                    }
                    format!("{} {}", "#".repeat(level), line)
                }
            }
            "ul" => self.render_list(el, '-', '.'),
            "ol" => self.render_list(el, '1', '.'),
            "hr" => "---".to_string(),
            "table" => self.render_table(el),
            "blockquote" => {
                let inner = self.render_children_blocks(&el.children);
                prefix_lines(inner.trim(), "> ", ">")
            }
            "task-list" => self.render_task_list(el, '-'),
            "image" => self.render_image(el),
            "br" => String::new(),
            _ => self.render_children_blocks(&el.children),
        }
    }

    fn render_paragraph(&mut self, el: &Element) -> String {
        let text = self.inline(&el.children);
        let text = trim_hard_breaks(text.trim());
        if text.trim().is_empty() {
            return String::new();
        }
        escape_line_starts(&text)
    }

    fn render_macro(&mut self, el: &Element, name: &str, raw: &str) -> String {
        match name {
            "code" | "noformat" => {
                let params = macros::macro_params(el);
                let lang = macros::macro_param(&params, "language")
                    .unwrap_or("")
                    .trim();
                // A ```confluence fence is a preserved block, whose text goes
                // up as markup: a code sample in that language is kept whole,
                // so its fence holds the macro and not the sample.
                if lang.eq_ignore_ascii_case("confluence") {
                    self.keep_verbatim = true;
                    return preserved_fence(raw);
                }
                let body = macros::plain_text_body(el).unwrap_or_default();
                let body = body.trim_matches('\n');
                let fence = "`".repeat(fence_len(body));
                format!("{fence}{lang}\n{body}\n{fence}")
            }
            n if macros::is_admonition(n) => {
                let alert = macros::admonition_to_alert(n).unwrap_or("NOTE");
                let params = macros::macro_params(el);
                let title = macros::macro_param(&params, "title")
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let body = macros::rich_text_body(el)
                    .map(|b| self.render_children_blocks(&b.children))
                    .unwrap_or_default();
                // The title on the alert line, `> [!NOTE] Title`: a bold first
                // paragraph is body text, never taken for the title.
                let head = if title.is_empty() {
                    format!("> [!{alert}]")
                } else {
                    format!("> [!{alert}] {}", escape_md(&title))
                };
                let body = body.trim();
                if body.is_empty() {
                    head
                } else {
                    format!("{head}\n{}", prefix_lines(body, "> ", ">"))
                }
            }
            "expand" => {
                let params = macros::macro_params(el);
                let title = macros::macro_param(&params, "title")
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let title = if title.is_empty() {
                    "Details".to_string()
                } else {
                    title
                };
                let body = macros::rich_text_body(el)
                    .map(|b| self.render_children_blocks(&b.children))
                    .unwrap_or_default();
                // Written the GitHub way, its blocks apart: paragraphs packed
                // tight would fuse on the way back. A `<details>` is one block
                // whatever blank lines it holds (see `mdblock::groups`).
                let body = body.trim();
                if body.is_empty() {
                    format!(
                        "<details><summary>{}</summary>\n</details>",
                        dom::escape_text(&title)
                    )
                } else {
                    format!(
                        "<details><summary>{}</summary>\n\n{}\n\n</details>",
                        dom::escape_text(&title),
                        body
                    )
                }
            }
            "toc" => TOC_MARKER.to_string(),
            "status" => {
                let params = macros::macro_params(el);
                let title = macros::macro_param(&params, "title")
                    .unwrap_or("")
                    .trim()
                    .to_string();
                // No Markdown spelling carries a lozenge and its colour back,
                // so its block is kept as it is: an edit beside it — another
                // cell of the same table — must not turn it into bold text.
                self.keep_verbatim = true;
                if title.is_empty() {
                    String::new()
                } else {
                    // The brackets are escaped so this is already the form a
                    // re-render produces: `**[X]**` would come back as
                    // `**\[X\]**` on the next pull and read as a spurious edit.
                    format!("**{}**", escape_md(&format!("[{title}]")))
                }
            }
            _ => preserved_fence(raw),
        }
    }

    fn render_list(&mut self, el: &Element, bullet: char, delim: char) -> String {
        let ordered = el.local() == "ol";
        let mut out = String::new();
        let start = el
            .attr("start")
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(1);
        for (index, li) in (start..).zip(el.child_elements().filter(|c| c.local() == "li")) {
            let marker = if ordered {
                format!("{index}{delim} ")
            } else {
                format!("{bullet} ")
            };
            let content = self.render_item_content(&li.children);
            if content.trim().is_empty() {
                out.push_str(marker.trim_end());
            } else {
                out.push_str(&indent_item(content.trim_end(), &marker));
            }
            out.push('\n');
        }
        out.trim_end().to_string()
    }

    fn render_task_list(&mut self, el: &Element, bullet: char) -> String {
        let mut out = String::new();
        for task in el.child_elements().filter(|c| c.local() == "task") {
            let done = task
                .child_local("task-status")
                .map(|s| s.text().trim().eq_ignore_ascii_case("complete"))
                .unwrap_or(false);
            let body = task
                .child_local("task-body")
                .map(|b| self.render_item_content(&b.children))
                .unwrap_or_default();
            let marker = format!("{bullet} [{}]", if done { 'x' } else { ' ' });
            let body = body.trim_end();
            if body.trim().is_empty() {
                out.push_str(&marker);
            } else {
                out.push_str(&indent_item(body, &format!("{marker} ")));
            }
            out.push('\n');
        }
        out.trim_end().to_string()
    }

    /// The blocks inside one list item / task body, joined so that nested lists
    /// hug their parent item and paragraphs stay loose.
    fn render_item_content(&mut self, nodes: &[Node]) -> String {
        let parts = self.blocks_in(nodes);
        let mut out = String::new();
        for (i, (is_list, text)) in parts.iter().enumerate() {
            if i > 0 {
                out.push_str(if *is_list { "\n" } else { "\n\n" });
            }
            out.push_str(text);
        }
        out
    }

    fn render_children_blocks(&mut self, nodes: &[Node]) -> String {
        self.blocks_in(nodes)
            .into_iter()
            .map(|(_, t)| t)
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// Split a run of children into block-level chunks, gathering loose inline
    /// content into implicit paragraphs.
    fn blocks_in(&mut self, nodes: &[Node]) -> Vec<(bool, String)> {
        let mut out: Vec<(bool, String)> = Vec::new();
        let mut pending: Vec<Node> = Vec::new();
        for node in nodes {
            let block_el = match node {
                Node::Element(el) if is_block_element(el) => Some(el),
                _ => None,
            };
            let Some(el) = block_el else {
                pending.push(node.clone());
                continue;
            };
            self.flush_inline(&mut pending, &mut out);
            let is_list = matches!(el.local(), "ul" | "ol" | "task-list");
            let text = match el.local() {
                "ul" => self.render_list(el, '-', '.'),
                "ol" => self.render_list(el, '1', '.'),
                "task-list" => self.render_task_list(el, '-'),
                _ => self.render_element(el, ""),
            };
            if !text.trim().is_empty() {
                out.push((is_list, text));
            }
        }
        self.flush_inline(&mut pending, &mut out);
        out
    }

    fn flush_inline(&mut self, pending: &mut Vec<Node>, out: &mut Vec<(bool, String)>) {
        if pending.is_empty() {
            return;
        }
        let text = self.inline(pending);
        pending.clear();
        let text = trim_hard_breaks(text.trim());
        if !text.trim().is_empty() {
            out.push((false, escape_line_starts(&text)));
        }
    }

    // -- tables ------------------------------------------------------------

    fn render_table(&mut self, el: &Element) -> String {
        let rows = collect_rows(el);
        let width = rows.iter().map(|r| r.len()).max().unwrap_or(0);
        if rows.is_empty() || width == 0 {
            return String::new();
        }
        let mut cells: Vec<Vec<String>> = Vec::new();
        for row in &rows {
            let mut line: Vec<String> = row
                .iter()
                .map(|c| {
                    let text = self.inline(&c.children);
                    let text = text.trim().replace("\\\n", "<br/>").replace('\n', " ");
                    let text = text.replace('|', "\\|");
                    if text.is_empty() {
                        " ".to_string()
                    } else {
                        text
                    }
                })
                .collect();
            line.resize(width, " ".to_string());
            cells.push(line);
        }
        format_table(&cells, width)
    }

    // -- inline ------------------------------------------------------------

    fn inline(&mut self, nodes: &[Node]) -> String {
        let merged = merge_adjacent_emphasis(nodes);
        let nodes = merged.as_deref().unwrap_or(nodes);
        let mut out = String::new();
        for (i, n) in nodes.iter().enumerate() {
            // What follows, for an emphasis that must know whether a letter
            // touches its closing delimiter.
            self.next_char = nodes.get(i + 1).and_then(first_char);
            self.inline_node(n, &mut out);
        }
        self.next_char = None;
        out
    }

    fn inline_node(&mut self, node: &Node, out: &mut String) {
        match node {
            Node::Text(c) => out.push_str(&escape_md(&collapse_ws(&dom::unescape(&c.raw)))),
            Node::CData(c) => out.push_str(&escape_md(&c.raw)),
            Node::Comment(_) | Node::Raw(_) => {}
            // `classify` preserves any block holding one, so this is never
            // reached; should it be, the block falls back to verbatim rather
            // than dropping what it could not read.
            Node::Deep(_) => self.keep_verbatim = true,
            Node::Element(el) => self.inline_element(el, out),
        }
    }

    fn inline_element(&mut self, el: &Element, out: &mut String) {
        if let Some(name) = macros::macro_name(el) {
            let rendered = self.render_macro(el, name, "");
            out.push_str(rendered.trim());
            return;
        }
        match el.local() {
            "strong" | "b" => self.wrap(el, "**", "**", out),
            "em" | "i" => self.wrap(el, "*", "*", out),
            "del" | "s" | "strike" => self.wrap(el, "~~", "~~", out),
            // No CommonMark spelling; inline HTML is the honest representation
            // and survives a round trip untouched.
            "u" | "ins" => self.wrap(el, "<u>", "</u>", out),
            "sub" => self.wrap(el, "<sub>", "</sub>", out),
            "sup" => self.wrap(el, "<sup>", "</sup>", out),
            "code" | "tt" => {
                let text = el.text();
                if text.is_empty() {
                    return;
                }
                // A mark cannot sit inside a code span, so a marker in here
                // wraps the whole span instead.
                let wrapping = self.marks_within(el);
                for mark in &wrapping {
                    self.push_sentinel(mark, true, out);
                }
                // Right after another code span, backticks would join the two
                // into one run: written as HTML there instead.
                if out.ends_with('`') {
                    out.push_str(&format!(
                        "<code>{}</code>",
                        escape_md(&dom::escape_text(&text))
                    ));
                } else {
                    let ticks = "`".repeat(longest_run(&text, '`') + 1);
                    let pad = if text.starts_with('`') || text.ends_with('`') {
                        " "
                    } else {
                        ""
                    };
                    out.push_str(&format!("{ticks}{pad}{text}{pad}{ticks}"));
                }
                for mark in wrapping.iter().rev() {
                    self.push_sentinel(mark, false, out);
                }
            }
            "inline-comment-marker" => {
                let known = if self.mark_mode {
                    el.attr_local("ref")
                        .and_then(|r| self.opts.inline_marks.get(r))
                        .cloned()
                } else {
                    None
                };
                match known {
                    Some(mark) => {
                        self.push_sentinel(&mark, true, out);
                        let inner = self.inline(&el.children);
                        out.push_str(&inner);
                        self.push_sentinel(&mark, false, out);
                    }
                    // Unknown (resolved, orphaned, not fetched): drop the wrapper.
                    None => {
                        let inner = self.inline(&el.children);
                        out.push_str(&inner);
                    }
                }
            }
            "br" => out.push_str("\\\n"),
            "a" => {
                let label = self.inline(&el.children);
                let href = el.attr("href").unwrap_or_default().to_string();
                let label = if label.trim().is_empty() {
                    escape_md(&href)
                } else {
                    label
                };
                let title = el.attr("title").map(dom::unescape).unwrap_or_default();
                out.push_str(&with_title(md_link(label.trim(), &href), &title));
            }
            "img" => {
                let alt = el.attr("alt").unwrap_or_default().to_string();
                let src = el.attr("src").unwrap_or_default().to_string();
                out.push_str(&md_image(&alt, &src));
            }
            "image" => out.push_str(&self.render_image(el)),
            "link" => self.render_link(el, out),
            "emoticon" => {
                if let Some(e) = macros::emoticon_text(el) {
                    out.push_str(&e);
                }
            }
            "time" => {
                // Shown as its date, but no Markdown spelling goes back as a
                // date element — the due date of a task — so the block is
                // kept as it is.
                self.keep_verbatim = true;
                if let Some(d) = el.attr_local("datetime") {
                    out.push_str(&escape_md(d));
                }
            }
            "p" => {
                let text = self.inline(&el.children);
                out.push_str(text.trim());
            }
            // span, ac:inline-comment-marker, ac:link-body, anything else we
            // recognised: render the children and drop the wrapper. This is the
            // "unmapped inline styling is accepted lossiness" of design 03 §3.
            _ => {
                let inner = self.inline(&el.children);
                out.push_str(&inner);
            }
        }
    }

    fn push_sentinel(&mut self, mark: &InlineMark, open: bool, out: &mut String) {
        let note = if open && self.previewed.insert(mark.id.clone()) {
            mark.preview.clone()
        } else {
            String::new()
        };
        self.sentinels.push(Sentinel {
            id: MarkId::Comment(mark.id.clone()),
            open,
            note,
        });
        out.push(marks::sentinel_char(self.sentinels.len() - 1));
    }

    /// Known inline comments whose marker is somewhere inside `el`.
    fn marks_within(&self, el: &Element) -> Vec<InlineMark> {
        if !self.mark_mode {
            return Vec::new();
        }
        let mut refs = Vec::new();
        fn collect(nodes: &[Node], refs: &mut Vec<String>) {
            for n in nodes {
                if let Node::Element(e) = n {
                    if e.local() == "inline-comment-marker" {
                        if let Some(r) = e.attr_local("ref") {
                            refs.push(r.to_string());
                        }
                    }
                    collect(&e.children, refs);
                }
            }
        }
        collect(&el.children, &mut refs);
        refs.iter()
            .filter_map(|r| self.opts.inline_marks.get(r))
            .cloned()
            .collect()
    }

    fn wrap(&mut self, el: &Element, open: &str, close: &str, out: &mut String) {
        let before = out.chars().last();
        let after = self.next_char;
        let inner = self.inline(&el.children);
        if inner.trim().is_empty() {
            out.push_str(&inner);
            return;
        }
        // Emphasis delimiters cannot hug whitespace, so push it outside.
        let lead: String = inner.chars().take_while(|c| c.is_whitespace()).collect();
        let trail_len = inner
            .chars()
            .rev()
            .take_while(|c| c.is_whitespace())
            .map(char::len_utf8)
            .sum::<usize>();
        let core = &inner[lead.len()..inner.len() - trail_len];
        // CommonMark refuses a delimiter run with punctuation inside and a
        // letter outside — `**Note:**text`, `**注意：**请` — and the asterisks
        // come back as text. With punctuation on an inner edge, the element is
        // written as inline HTML, which passes through whatever is around it.
        let is_punct = |c: char| !c.is_alphanumeric() && !c.is_whitespace();
        let touches = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        // And a delimiter written right after another of the same character
        // fuses with it into one run: `**a***b*` still reads as two, but
        // `**a***(bar)*` does not — a run between a letter and punctuation
        // only closes. Such emphasis is written as HTML too.
        let fuses = lead.is_empty()
            && before.is_some_and(|c| open.starts_with(c))
            && core.chars().next().is_some_and(is_punct);
        let refused = fuses
            || (lead.is_empty() && touches(before) && core.chars().next().is_some_and(is_punct))
            || (trail_len == 0 && touches(after) && core.chars().last().is_some_and(is_punct));
        let (open, close) = match (open, refused) {
            ("**", true) => ("<strong>", "</strong>"),
            ("*", true) => ("<em>", "</em>"),
            ("~~", true) => ("<del>", "</del>"),
            _ => (open, close),
        };
        out.push_str(&lead);
        out.push_str(open);
        out.push_str(core);
        out.push_str(close);
        out.push_str(&inner[inner.len() - trail_len..]);
    }

    fn render_image(&mut self, el: &Element) -> String {
        let alt = el
            .attr_local("alt")
            .or_else(|| el.attr_local("title"))
            .unwrap_or("")
            .to_string();
        let title = el
            .attr_local("title")
            .map(dom::unescape)
            .unwrap_or_default();
        self.keep_if_elsewhere(el);
        let src = el
            .child_elements()
            .find_map(|c| match c.local() {
                "attachment" => Some(self.attachment_path(c.attr_local("filename").unwrap_or(""))),
                "url" => Some(c.attr_local("value").unwrap_or("").to_string()),
                _ => None,
            })
            .unwrap_or_default();
        with_title(md_image(&alt, &src), &title)
    }

    /// A file attached to another page — an `ri:attachment` with the page
    /// (or blog post) it hangs off inside it — has no place in this page's
    /// sidecar: written as a sidecar path it would go back as this page's
    /// attachment, and break. Its block is kept as it is.
    fn keep_if_elsewhere(&mut self, el: &Element) {
        let elsewhere = el
            .child_elements()
            .filter(|c| c.local() == "attachment")
            .any(|a| a.child_elements().next().is_some());
        if elsewhere {
            self.keep_verbatim = true;
        }
    }

    /// The sidecar path of an attachment. `%` and `#` in its name are
    /// percent-encoded — a Markdown link would read them as an escape and a
    /// fragment — and push decodes them back.
    fn attachment_path(&self, filename: &str) -> String {
        let filename = filename.replace('%', "%25").replace('#', "%23");
        if self.opts.attachment_dir.is_empty() {
            filename
        } else {
            format!(
                "{}/{}",
                self.opts.attachment_dir.trim_end_matches('/'),
                filename
            )
        }
    }

    fn render_link(&mut self, el: &Element, out: &mut String) {
        let anchor = el.attr_local("anchor").unwrap_or("").to_string();
        let body = el
            .child_elements()
            .find(|c| matches!(c.local(), "plain-text-link-body" | "link-body"));
        let mut label = match body {
            Some(b) if b.local() == "plain-text-link-body" => escape_md(&b.text()),
            Some(b) => self.inline(&b.children),
            None => String::new(),
        };
        let label_from_body = !label.trim().is_empty();

        let target = el.child_elements().find(|c| {
            matches!(
                c.local(),
                "page" | "user" | "attachment" | "url" | "blog-post" | "space"
            )
        });
        let mut href = match target {
            Some(t) if matches!(t.local(), "page" | "blog-post") => {
                let title = t.attr_local("content-title").unwrap_or("").to_string();
                let space = t
                    .attr_local("space-key")
                    .unwrap_or(self.opts.space_key.as_str())
                    .to_string();
                let id = t.attr_local("content-id").unwrap_or("").to_string();
                // A link by id alone to a page confed has no file or title for
                // has nowhere to point: rendered, it would lead to the space,
                // and go back up as that.
                let title = match self.opts.page_titles.get(&id) {
                    Some(known) if title.is_empty() => known.clone(),
                    _ => title,
                };
                if title.is_empty()
                    && !id.is_empty()
                    && !self.opts.page_links.by_id.contains_key(&id)
                {
                    self.keep_verbatim = true;
                }
                if !label_from_body {
                    label = escape_md(&title);
                }
                self.page_href(&id, &title, &space)
            }
            Some(t) if t.local() == "user" => {
                let id = t
                    .attr_local("account-id")
                    .or_else(|| t.attr_local("userkey"))
                    .or_else(|| t.attr_local("username"))
                    .unwrap_or("")
                    .to_string();
                match self.opts.users.get(&id) {
                    Some(user) => {
                        if !label_from_body {
                            label = format!("@{}", escape_md(&user.display_name));
                        }
                        user.profile_url.clone()
                    }
                    None => {
                        // Nothing sensible can be written; the caller keeps the
                        // block as it was.
                        self.keep_verbatim = true;
                        String::new()
                    }
                }
            }
            Some(t) if t.local() == "attachment" => {
                self.keep_if_elsewhere(el);
                let file = t.attr_local("filename").unwrap_or("").to_string();
                if !label_from_body {
                    label = escape_md(&file);
                }
                self.attachment_path(&file)
            }
            Some(t) if t.local() == "url" => t.attr_local("value").unwrap_or("").to_string(),
            Some(t) if t.local() == "space" => {
                let key = t.attr_local("space-key").unwrap_or("").to_string();
                if !label_from_body {
                    label = escape_md(&key);
                }
                format!(
                    "{}/spaces/{}",
                    self.opts.base_url.trim_end_matches('/'),
                    key
                )
            }
            _ => String::new(),
        };
        if !anchor.is_empty() {
            // Spaces are encoded rather than turned into `-`, so the anchor
            // goes back as the name it is, not as one with hyphens.
            href.push('#');
            href.push_str(&anchor.replace('%', "%25").replace(' ', "%20"));
        }
        if label.trim().is_empty() {
            label = escape_md(&href);
        }
        out.push_str(&md_link(label.trim(), &href));
    }

    /// A page link becomes a relative `.md` path when confed knows where that
    /// page lives locally, and an absolute site URL when it does not.
    fn page_href(&self, id: &str, title: &str, space: &str) -> String {
        // A title alone means this space's page. A link that names another
        // space is that space's page, even when this one has a page of that
        // title: the file link would hide a link that leads elsewhere — or
        // nowhere.
        let own = space.is_empty() || space == self.opts.space_key;
        let space = if space.is_empty() {
            self.opts.space_key.as_str()
        } else {
            space
        };
        if let Some(path) = self.opts.page_links.find(id, title, space, own) {
            return path.clone();
        }
        let base = self.opts.base_url.trim_end_matches('/');
        let title_enc = percent_encode_path(title);
        if space.is_empty() {
            format!("{base}/{title_enc}")
        } else {
            format!("{base}/display/{space}/{title_enc}")
        }
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Wrap raw storage bytes in a fence that their own content cannot close early.
///
/// The body is the source subtree, laid out across lines by [`crate::pretty`]:
/// somebody is expected to read and edit this, and a macro Confluence shipped as
/// one 4000-byte line is not editable. Only whitespace between block-level
/// siblings moves, so the fence still says exactly what the source said — and on
/// push it goes back up exactly as the fence holds it.
pub fn preserved_fence(raw: &str) -> String {
    let body = crate::pretty::format(raw);
    let fence = "`".repeat(fence_len(&body));
    format!("{fence}confluence\n{body}\n{fence}")
}

fn fence_len(body: &str) -> usize {
    (longest_run(body, '`') + 1).max(3)
}

fn longest_run(s: &str, c: char) -> usize {
    let mut best = 0;
    let mut run = 0;
    for ch in s.chars() {
        if ch == c {
            run += 1;
            best = best.max(run);
        } else {
            run = 0;
        }
    }
    best
}

fn is_block_element(el: &Element) -> bool {
    if let Some(name) = macros::macro_name(el) {
        return name != "status";
    }
    matches!(
        el.local(),
        "p" | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "table"
            | "blockquote"
            | "hr"
            | "div"
            | "task-list"
    )
}

/// The cell a Cloud table with numbered rows starts each row with.
pub(crate) fn is_numbering_cell(cell: &Element) -> bool {
    cell.attr("class")
        .is_some_and(|c| c.split_whitespace().any(|c| c == "numberingColumn"))
}

fn collect_rows(table: &Element) -> Vec<Vec<Element>> {
    let mut rows = Vec::new();
    collect_rows_into(table, &mut rows);
    rows
}

fn collect_rows_into(el: &Element, rows: &mut Vec<Vec<Element>>) {
    for child in el.child_elements() {
        match child.local() {
            // A numbered-rows table (Cloud) puts the row's number in a cell
            // of its own before the others: presentation, not a column.
            "tr" => rows.push(
                child
                    .child_elements()
                    .filter(|c| matches!(c.local(), "td" | "th") && !is_numbering_cell(c))
                    .cloned()
                    .collect(),
            ),
            "thead" | "tbody" | "tfoot" => collect_rows_into(child, rows),
            _ => {}
        }
    }
}

/// Collapse runs of whitespace into one space, as HTML does: ASCII
/// whitespace only — an em space or a thin space is a character the author
/// chose — plus the non-breaking space, which confed reads as a plain one.
fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_ws = false;
    for c in s.chars() {
        if c.is_ascii_whitespace() || c == '\u{a0}' {
            if !in_ws {
                out.push(' ');
            }
            in_ws = true;
        } else {
            out.push(c);
            in_ws = false;
        }
    }
    out
}

/// Escape the characters that would otherwise be read as Markdown syntax.
///
/// Deliberately conservative: `_` inside a word and a lone `~` are left alone,
/// because escaping them turns ordinary prose (`snake_case`, `~5 min`) into
/// line noise and neither is emphasis in that position.
pub fn escape_md(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    for (i, &c) in chars.iter().enumerate() {
        let escape = match c {
            '\\' | '`' | '*' | '[' | ']' | '<' => true,
            '_' => {
                let prev_word = i > 0 && chars[i - 1].is_alphanumeric();
                let next_word = chars.get(i + 1).is_some_and(|c| c.is_alphanumeric());
                !(prev_word && next_word)
            }
            // Every tilde of a run: leaving the last one bare would let it
            // pair with a real `~~` beside it.
            '~' => chars.get(i + 1) == Some(&'~') || (i > 0 && chars[i - 1] == '~'),
            // Only when it looks like an entity comrak would decode.
            '&' => looks_like_entity(&chars[i + 1..]),
            _ => false,
        };
        if escape {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn looks_like_entity(rest: &[char]) -> bool {
    let mut n = 0;
    let mut iter = rest.iter();
    let mut first = iter.next();
    if first == Some(&'#') {
        first = iter.next();
    }
    let mut cur = first;
    while let Some(c) = cur {
        if *c == ';' {
            return n > 0;
        }
        if !c.is_ascii_alphanumeric() || n > 10 {
            return false;
        }
        n += 1;
        cur = iter.next();
    }
    false
}

/// Neutralise leading characters that would turn a paragraph line into a
/// heading, list item, quote or thematic break.
fn escape_line_starts(text: &str) -> String {
    text.split('\n')
        .map(|line| {
            let trimmed = line.trim_start();
            let indent = &line[..line.len() - trimmed.len()];
            let escaped = match trimmed.chars().next() {
                Some(c @ ('#' | '>' | '-' | '+' | '=')) => {
                    format!("\\{c}{}", &trimmed[c.len_utf8()..])
                }
                Some(c) if c.is_ascii_digit() => {
                    let digits: String =
                        trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
                    let rest = &trimmed[digits.len()..];
                    if rest.starts_with('.') || rest.starts_with(')') {
                        format!("{digits}\\{rest}")
                    } else {
                        trimmed.to_string()
                    }
                }
                _ => trimmed.to_string(),
            };
            format!("{indent}{escaped}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn prefix_lines(text: &str, prefix: &str, blank_prefix: &str) -> String {
    text.split('\n')
        .map(|l| {
            if l.trim().is_empty() {
                blank_prefix.to_string()
            } else {
                format!("{prefix}{l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Prefix the first line with `marker` and indent the rest to line up under it.
fn indent_item(content: &str, marker: &str) -> String {
    let pad = " ".repeat(marker.chars().count());
    let mut out = String::new();
    for (i, line) in content.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if i == 0 {
            out.push_str(marker);
            out.push_str(line);
        } else if !line.trim().is_empty() {
            out.push_str(&pad);
            out.push_str(line);
        }
    }
    out
}

/// The delimiter an element is written with, for the ones that are written
/// with one: those two of which side by side fuse into a single run.
fn emphasis_kind(node: &Node) -> Option<&'static str> {
    let el = node.as_element()?;
    if el.name.contains(':') || !el.attrs.is_empty() {
        return None;
    }
    match el.local() {
        "strong" | "b" => Some("**"),
        "em" | "i" => Some("*"),
        "del" | "s" | "strike" => Some("~~"),
        _ => None,
    }
}

/// `nodes` with each run of adjacent same-kind emphasis made one element, or
/// `None` when there is none. Confluence's editor writes
/// `<strong>a</strong><strong>b</strong>`; rendered apart that is
/// `**a****b**`, which CommonMark reads back as one bold `a****b`. Merged,
/// it is `**ab**`, which looks the same and comes back the same.
fn merge_adjacent_emphasis(nodes: &[Node]) -> Option<Vec<Node>> {
    let adjacent = nodes.windows(2).any(|pair| {
        emphasis_kind(&pair[0]).is_some() && emphasis_kind(&pair[0]) == emphasis_kind(&pair[1])
    });
    if !adjacent {
        return None;
    }
    let mut out: Vec<Node> = Vec::with_capacity(nodes.len());
    for node in nodes {
        let kind = emphasis_kind(node);
        if let (Some(kind), Some(Node::Element(prev))) = (kind, out.last_mut()) {
            let same = emphasis_kind(&Node::Element(prev.clone())) == Some(kind);
            if same {
                if let Node::Element(el) = node {
                    prev.children.extend(el.children.iter().cloned());
                    prev.span.1 = el.span.1;
                }
                continue;
            }
        }
        out.push(node.clone());
    }
    Some(out)
}

/// A heading is one line: its hard breaks (`\` before a newline) and plain
/// newlines become spaces. Every other backslash is an escape the inline
/// renderer wrote on purpose, and stays.
fn heading_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('\n') => out.push(' '),
                // A hard break at the very end, which the trim left behind.
                None => {}
                Some(next) => {
                    out.push('\\');
                    out.push(next);
                }
            },
            '\n' => out.push(' '),
            _ => out.push(c),
        }
    }
    out.trim_end().to_string()
}

/// A paragraph's trailing line breaks, all of them: they break before
/// nothing. Trimming only the last one left a paragraph of two breaks as a
/// lone `\`, which comes back up as a backslash nobody wrote.
///
/// A break is a backslash before a newline; an escaped backslash is two. So
/// a run of trailing backslashes ends in a break only when it is odd.
fn trim_hard_breaks(text: &str) -> String {
    let mut text = text.trim_end();
    loop {
        let run = text.len() - text.trim_end_matches('\\').len();
        if run.is_multiple_of(2) {
            return text.to_string();
        }
        text = text[..text.len() - 1].trim_end();
    }
}

fn md_link(label: &str, href: &str) -> String {
    format!("[{}]({})", label, wrap_destination(href))
}

/// A link or image with its title: `[label](dest "title")`.
fn with_title(link: String, title: &str) -> String {
    if title.trim().is_empty() {
        return link;
    }
    let escaped = title.replace('\\', "\\\\").replace('"', "\\\"");
    format!("{} \"{escaped}\")", link.strip_suffix(')').unwrap_or(&link))
}

fn md_image(alt: &str, src: &str) -> String {
    format!("![{}]({})", escape_md(alt), wrap_destination(src))
}

/// The first character a node renders as, near enough to tell a letter from
/// punctuation or space.
fn first_char(node: &Node) -> Option<char> {
    match node {
        Node::Text(c) => dom::unescape(&c.raw).chars().next(),
        Node::CData(c) => c.raw.chars().next(),
        Node::Element(el) => el.text().chars().next(),
        _ => None,
    }
}

/// Markdown link destinations cannot contain spaces or parentheses unless they
/// are wrapped in angle brackets.
fn wrap_destination(href: &str) -> String {
    if href.contains(char::is_whitespace) || href.contains('(') || href.contains(')') {
        format!("<{}>", href.replace('<', "%3C").replace('>', "%3E"))
    } else {
        href.to_string()
    }
}

fn percent_encode_path(s: &str) -> String {
    use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
    utf8_percent_encode(s, NON_ALPHANUMERIC).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn md(storage: &str) -> String {
        let opts = ConvertOptions {
            attachment_dir: ".page".into(),
            ..Default::default()
        };
        crate::storage_to_markdown(storage, &opts).unwrap().markdown
    }

    #[test]
    fn headings_and_emphasis() {
        assert_eq!(md("<h2>Title</h2>"), "## Title\n");
        assert_eq!(
            md("<p><strong>a</strong> <em>b</em> <del>c</del></p>"),
            "**a** *b* ~~c~~\n"
        );
        assert_eq!(
            md("<p><u>u</u><sub>s</sub><sup>p</sup></p>"),
            "<u>u</u><sub>s</sub><sup>p</sup>\n"
        );
    }

    /// A heading keeps the escapes its text needs: dropping them turned
    /// `C:\tmp` into `C:tmp` and an escaped `<T>` into a live tag.
    #[test]
    fn headings_keep_their_escapes_and_lose_only_their_breaks() {
        assert_eq!(
            md("<h2>C:\\tmp and Vec&lt;T&gt;</h2>"),
            "## C:\\\\tmp and Vec\\<T>\n"
        );
        assert_eq!(md("<h3>one<br/>two</h3>"), "### one two\n");
        assert_eq!(md("<h3>trailing<br/></h3>"), "### trailing\n");
        assert_eq!(md("<h1>path\\<br/>next</h1>"), "# path\\\\ next\n");

        let opts = ConvertOptions {
            attachment_dir: ".page".into(),
            ..Default::default()
        };
        let storage =
            crate::markdown_to_storage(&md("<h2>C:\\tmp and Vec&lt;T&gt;</h2>"), &opts).unwrap();
        assert_eq!(
            storage, "<h2>C:\\tmp and Vec&lt;T&gt;</h2>",
            "the round trip is exact"
        );
    }

    #[test]
    fn emphasis_does_not_hug_whitespace() {
        assert_eq!(md("<p><strong> bold </strong>text</p>"), "**bold** text\n");
    }

    #[test]
    fn entities_are_expanded() {
        assert_eq!(md("<p>a&nbsp;&mdash;&nbsp;b</p>"), "a \u{2014} b\n");
    }

    /// Lists side by side stay apart however many there are, and with an
    /// empty spacer paragraph between them that renders to nothing.
    #[test]
    fn adjacent_ordered_lists_never_share_a_delimiter() {
        assert_eq!(
            md("<ol><li>a</li></ol><ol><li>b</li></ol><ol><li>c</li></ol>"),
            "1. a\n\n1) b\n\n1. c\n"
        );
        assert_eq!(
            md("<ol><li>a</li></ol><p></p><ol><li>b</li></ol>"),
            "1. a\n\n1) b\n"
        );
    }

    #[test]
    fn a_run_of_tildes_in_struck_text_stays_text() {
        assert_eq!(md("<p><del>a~~~~b</del></p>"), "~~a\\~\\~\\~\\~b~~\n");
        assert_eq!(
            md("<p>about ~5 min</p>"),
            "about ~5 min\n",
            "a lone tilde is left alone"
        );
    }

    /// Trailing breaks go, however many; an escaped backslash before them
    /// stays.
    #[test]
    fn adjacent_emphasis_of_one_kind_is_written_as_one() {
        assert_eq!(
            md("<p><strong>a</strong><strong>b</strong></p>"),
            "**ab**\n"
        );
        assert_eq!(md("<p><em>a</em><em>b</em> <em>c</em></p>"), "*ab* *c*\n");
        assert_eq!(md("<p><strong>a</strong><em>b</em></p>"), "**a***b*\n");
    }

    #[test]
    fn a_paragraph_of_breaks_renders_to_nothing() {
        assert_eq!(md("<p><br/><br/></p><p>x</p>"), "x\n");
        assert_eq!(md("<p>a<br/><br/><br/></p>"), "a\n");
        assert_eq!(md("<p>a<br/> <br/></p>"), "a\n");
        assert_eq!(md("<p>C:\\<br/></p>"), "C:\\\\\n");
        assert_eq!(md("<p>C:\\</p>"), "C:\\\\\n");
    }

    #[test]
    fn hr_and_br() {
        assert_eq!(md("<hr/>"), "---\n");
        assert_eq!(md("<p>a<br/>b</p>"), "a\\\nb\n");
    }

    #[test]
    fn nested_lists() {
        assert_eq!(
            md("<ul><li>a<ul><li>b</li></ul></li><li>c</li></ul>"),
            "- a\n  - b\n- c\n"
        );
    }

    #[test]
    fn ordered_lists_number_up() {
        assert_eq!(md("<ol><li>a</li><li>b</li></ol>"), "1. a\n2. b\n");
    }

    #[test]
    fn adjacent_lists_alternate_markers_so_they_stay_separate_blocks() {
        assert_eq!(md("<ul><li>a</li></ul><ul><li>b</li></ul>"), "- a\n\n* b\n");
    }

    #[test]
    fn task_lists() {
        let out = md(concat!(
            "<ac:task-list>",
            "<ac:task><ac:task-status>complete</ac:task-status><ac:task-body>done</ac:task-body></ac:task>",
            "<ac:task><ac:task-status>incomplete</ac:task-status><ac:task-body>todo</ac:task-body></ac:task>",
            "</ac:task-list>"
        ));
        assert_eq!(out, "- [x] done\n- [ ] todo\n");
    }

    #[test]
    fn code_macro_becomes_a_fence() {
        let out = md(
            r#"<ac:structured-macro ac:name="code"><ac:parameter ac:name="language">rust</ac:parameter><ac:plain-text-body><![CDATA[fn a() {}]]></ac:plain-text-body></ac:structured-macro>"#,
        );
        assert_eq!(out, "```rust\nfn a() {}\n```\n");
    }

    #[test]
    fn code_body_with_backticks_gets_a_longer_fence() {
        let out = md(
            r#"<ac:structured-macro ac:name="code"><ac:plain-text-body><![CDATA[a ``` b]]></ac:plain-text-body></ac:structured-macro>"#,
        );
        assert_eq!(out, "````\na ``` b\n````\n");
    }

    #[test]
    fn admonitions_become_alerts() {
        let out = md(
            r#"<ac:structured-macro ac:name="warning"><ac:parameter ac:name="title">Careful</ac:parameter><ac:rich-text-body><p>Do not.</p></ac:rich-text-body></ac:structured-macro>"#,
        );
        assert_eq!(out, "> [!WARNING] Careful\n> Do not.\n");
    }

    #[test]
    fn simple_table_becomes_gfm() {
        let out = md("<table><tbody><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></tbody></table>");
        assert_eq!(out, "| A   | B   |\n| --- | --- |\n| 1   | 2   |\n");
    }

    #[test]
    fn colspan_table_is_preserved_verbatim() {
        let src = r#"<table><tbody><tr><td colspan="2">wide</td></tr></tbody></table>"#;
        assert_eq!(
            md(src),
            concat!(
                "```confluence\n",
                "<table>\n  <tbody>\n    <tr>\n      <td colspan=\"2\">wide</td>\n    </tr>\n  </tbody>\n</table>\n",
                "```\n"
            )
        );
    }

    #[test]
    fn unknown_macro_is_preserved_verbatim() {
        let src = r#"<ac:structured-macro ac:name="jira" ac:macro-id="7f1a"><ac:parameter ac:name="key">PROJ-142</ac:parameter></ac:structured-macro>"#;
        assert_eq!(
            md(src),
            concat!(
                "```confluence\n",
                "<ac:structured-macro ac:name=\"jira\" ac:macro-id=\"7f1a\">\n",
                "  <ac:parameter ac:name=\"key\">PROJ-142</ac:parameter>\n",
                "</ac:structured-macro>\n",
                "```\n"
            )
        );
    }

    #[test]
    fn attachment_image_uses_the_attachment_dir() {
        assert_eq!(
            md(r#"<ac:image ac:alt="Chart"><ri:attachment ri:filename="chart.png"/></ac:image>"#),
            "![Chart](.page/chart.png)\n"
        );
    }

    #[test]
    fn image_with_width_falls_back_to_preserved() {
        let src = r#"<ac:image ac:width="300"><ri:attachment ri:filename="c.png"/></ac:image>"#;
        assert_eq!(md(src), format!("```confluence\n{src}\n```\n"));
    }

    #[test]
    fn emoticons_render_as_emoji() {
        assert_eq!(
            md(r#"<p>ok <ac:emoticon ac:name="thumbs-up"/></p>"#),
            "ok \u{1f44d}\n"
        );
    }

    #[test]
    fn empty_paragraphs_are_dropped_but_their_bytes_are_not() {
        let storage = "<p>a</p><p></p><p>b</p>";
        let c = crate::storage_to_markdown(storage, &ConvertOptions::default()).unwrap();
        assert_eq!(c.markdown, "a\n\nb\n");
        assert_eq!(c.block_map.len(), 2);
    }

    #[test]
    fn block_map_invariants_hold() {
        let storage = "<h1>T</h1><p>a</p><ul><li>x</li></ul><hr/>";
        let c = crate::storage_to_markdown(storage, &ConvertOptions::default()).unwrap();
        c.block_map.validate_spans(storage).unwrap();
        c.block_map.validate_md_spans().unwrap();
        for (i, b) in c.block_map.blocks.iter().enumerate() {
            let text = c.block_map.block_markdown(i, &c.markdown).unwrap();
            assert_eq!(b.hash, hash_text(&text));
            assert_eq!(
                &storage[b.storage_span.0..b.storage_span.1].len(),
                &(b.storage_span.1 - b.storage_span.0)
            );
        }
    }

    #[test]
    fn markdown_metacharacters_in_text_are_escaped() {
        assert_eq!(md("<p>a * b [d] &lt;e&gt;</p>"), "a \\* b \\[d\\] \\<e>\n");
        assert_eq!(md("<p>snake_case_name</p>"), "snake_case_name\n");
    }

    #[test]
    fn a_paragraph_that_starts_like_a_list_is_escaped() {
        assert_eq!(md("<p>- not a list</p>"), "\\- not a list\n");
        assert_eq!(md("<p>1. not ordered</p>"), "1\\. not ordered\n");
    }

    #[test]
    fn expand_becomes_a_single_html_block() {
        let out = md(
            r#"<ac:structured-macro ac:name="expand"><ac:parameter ac:name="title">More</ac:parameter><ac:rich-text-body><p>hidden</p></ac:rich-text-body></ac:structured-macro>"#,
        );
        assert_eq!(
            out,
            "<details><summary>More</summary>\n\nhidden\n\n</details>\n"
        );
    }

    #[test]
    fn an_expands_blocks_stay_apart_through_an_edit() {
        let storage = r#"<ac:structured-macro ac:name="expand"><ac:parameter ac:name="title">More</ac:parameter><ac:rich-text-body><p>one</p><p>two</p><ul><li>x</li></ul><p>three</p></ac:rich-text-body></ac:structured-macro>"#;
        let opts = ConvertOptions::default();
        let base = crate::storage_to_markdown(storage, &opts).unwrap();
        assert_eq!(base.block_map.blocks.len(), 1, "{}", base.markdown);
        let edited = base.markdown.replace("one", "ONE");
        let out = crate::markdown_to_storage_patched(
            storage,
            &base.block_map,
            &base.markdown,
            &edited,
            &opts,
        )
        .unwrap();
        assert!(
            out.contains("<ac:rich-text-body><p>ONE</p><p>two</p><ul><li>x</li></ul><p>three</p></ac:rich-text-body>"),
            "{out}"
        );
    }

    #[test]
    fn page_links_resolve_to_relative_paths_when_known() {
        let mut opts = ConvertOptions::default();
        opts.page_links
            .by_title
            .insert("Runbook".into(), "runbook.md".into());
        let src = r#"<p><ac:link><ri:page ri:content-title="Runbook"/><ac:plain-text-link-body><![CDATA[the runbook]]></ac:plain-text-link-body></ac:link></p>"#;
        let out = crate::storage_to_markdown(src, &opts).unwrap().markdown;
        assert_eq!(out, "[the runbook](runbook.md)\n");
    }

    #[test]
    fn a_link_to_another_spaces_page_is_never_taken_for_a_local_one_of_that_title() {
        let mut opts = ConvertOptions {
            base_url: "https://wiki.example.com".into(),
            space_key: "DOCS".into(),
            ..Default::default()
        };
        opts.page_links
            .by_title
            .insert("Runbook".into(), "runbook.md".into());
        opts.page_links
            .by_space_title
            .insert(("DOCS".into(), "Runbook".into()), "runbook.md".into());
        let other =
            r#"<p><ac:link><ri:page ri:space-key="ENG" ri:content-title="Runbook"/></ac:link></p>"#;
        let out = crate::storage_to_markdown(other, &opts).unwrap().markdown;
        assert_eq!(
            out,
            "[Runbook](https://wiki.example.com/display/ENG/Runbook)\n"
        );
        let own = r#"<p><ac:link><ri:page ri:space-key="DOCS" ri:content-title="Runbook"/></ac:link></p>"#;
        assert_eq!(
            crate::storage_to_markdown(own, &opts).unwrap().markdown,
            "[Runbook](runbook.md)\n"
        );
    }

    #[test]
    fn unresolvable_page_links_fall_back_to_an_absolute_url() {
        let opts = ConvertOptions {
            base_url: "https://wiki.example.com".into(),
            ..Default::default()
        };
        let src = r#"<p><ac:link><ri:page ri:space-key="DEV" ri:content-title="Other Page"/></ac:link></p>"#;
        let out = crate::storage_to_markdown(src, &opts).unwrap().markdown;
        assert_eq!(
            out,
            "[Other Page](https://wiki.example.com/display/DEV/Other%20Page)\n"
        );
    }
}

#[cfg(test)]
mod inline_mark_tests {
    use crate::{ConvertOptions, InlineMark};

    fn opts(pairs: &[(&str, &str, &str)]) -> ConvertOptions {
        let mut o = ConvertOptions::default();
        for (r, id, preview) in pairs {
            o.inline_marks.insert(
                r.to_string(),
                InlineMark {
                    id: id.to_string(),
                    preview: preview.to_string(),
                },
            );
        }
        o
    }

    const MARKED: &str = "<p>This sentence has <ac:inline-comment-marker ac:ref=\"9f2c-1\">a commented span</ac:inline-comment-marker> in the middle.</p>";

    #[test]
    fn a_known_marker_renders_as_a_mark() {
        let c = crate::storage_to_markdown(MARKED, &opts(&[("9f2c-1", "77120", "Alice: Really?")]))
            .unwrap();
        assert_eq!(
            c.markdown,
            "This sentence has <!--c 77120 Alice: Really?-->a commented span<!--/c 77120--> in the middle.\n"
        );
    }

    #[test]
    fn an_unknown_marker_is_dropped_as_before() {
        let c = crate::storage_to_markdown(MARKED, &opts(&[("other", "1", "")])).unwrap();
        assert_eq!(
            c.markdown,
            "This sentence has a commented span in the middle.\n"
        );
    }

    #[test]
    fn the_block_map_is_identical_with_and_without_marks() {
        let plain = crate::storage_to_markdown(MARKED, &ConvertOptions::default()).unwrap();
        let marked =
            crate::storage_to_markdown(MARKED, &opts(&[("9f2c-1", "77120", "p")])).unwrap();
        assert_eq!(plain.block_map.blocks.len(), marked.block_map.blocks.len());
        for (a, b) in plain.block_map.blocks.iter().zip(&marked.block_map.blocks) {
            assert_eq!(a.hash, b.hash);
            assert_eq!(a.md_span, b.md_span);
        }
        assert_eq!(crate::marks::strip(&marked.markdown).body, plain.markdown);
    }

    #[test]
    fn a_marker_inside_a_code_span_wraps_the_span() {
        let storage = "<p>run <code>conf<ac:inline-comment-marker ac:ref=\"m\">ed</ac:inline-comment-marker> push</code> now</p>";
        let c = crate::storage_to_markdown(storage, &opts(&[("m", "5", "")])).unwrap();
        assert_eq!(c.markdown, "run <!--c 5-->`confed push`<!--/c 5--> now\n");
    }

    #[test]
    fn a_marker_across_emphasis_still_parses_as_emphasis() {
        let storage = "<p>see <strong>bold <ac:inline-comment-marker ac:ref=\"m\">text</ac:inline-comment-marker></strong><ac:inline-comment-marker ac:ref=\"m\"> after</ac:inline-comment-marker> it</p>";
        let c = crate::storage_to_markdown(storage, &opts(&[("m", "5", "n")])).unwrap();
        assert_eq!(
            c.markdown,
            "see **bold <!--c 5 n-->text** after<!--/c 5--> it\n"
        );
        let back = crate::markdown_to_storage(
            &crate::marks::strip(&c.markdown).body,
            &ConvertOptions::default(),
        )
        .unwrap();
        assert!(back.contains("<strong>bold text</strong>"), "{back}");
    }

    #[test]
    fn a_comment_across_two_blocks_previews_once() {
        let storage = "<p>one <ac:inline-comment-marker ac:ref=\"m\">two</ac:inline-comment-marker></p><p><ac:inline-comment-marker ac:ref=\"m\">three</ac:inline-comment-marker> four</p>";
        let c = crate::storage_to_markdown(storage, &opts(&[("m", "5", "note")])).unwrap();
        assert_eq!(
            c.markdown,
            "one <!--c 5 note-->two<!--/c 5-->\n\nt<!--c 5-->hree<!--/c 5--> four\n"
        );
    }

    #[test]
    fn a_marker_inside_a_preserved_block_stays_raw() {
        let storage = "<ac:structured-macro ac:name=\"jira\"><ac:parameter ac:name=\"key\"><ac:inline-comment-marker ac:ref=\"m\">P-1</ac:inline-comment-marker></ac:parameter></ac:structured-macro>";
        let c = crate::storage_to_markdown(storage, &opts(&[("m", "5", "")])).unwrap();
        assert!(c.markdown.starts_with("```confluence\n"));
        assert!(!c.markdown.contains("<!--c"), "{}", c.markdown);
    }

    #[test]
    fn two_comments_on_the_same_text_nest() {
        let storage = "<p>see <ac:inline-comment-marker ac:ref=\"a\"><ac:inline-comment-marker ac:ref=\"b\">this</ac:inline-comment-marker></ac:inline-comment-marker> now</p>";
        let c =
            crate::storage_to_markdown(storage, &opts(&[("a", "1", ""), ("b", "2", "")])).unwrap();
        assert_eq!(
            c.markdown,
            "see <!--c 1--><!--c 2-->this<!--/c 2--><!--/c 1--> now\n"
        );
    }

    #[test]
    fn a_comment_split_across_a_code_span_covers_all_of_it() {
        // Confluence splits one comment into same-ref markers around <code>.
        let storage = "<p>(see <ac:inline-comment-marker ac:ref=\"m\">(</ac:inline-comment-marker><code><ac:inline-comment-marker ac:ref=\"m\">init time</ac:inline-comment-marker></code>) here</p>";
        let c = crate::storage_to_markdown(storage, &opts(&[("m", "5", "")])).unwrap();
        assert_eq!(c.markdown, "(see <!--c 5-->(`init time`<!--/c 5-->) here\n");
    }

    #[test]
    fn a_comment_starting_a_list_item_steps_one_character_in() {
        // `<!--` at the start of an item's content would open an HTML block,
        // so the opener moves past the first character; the text is unchanged.
        let storage = "<ol><li><ac:inline-comment-marker ac:ref=\"m\">pseudo: <strong>unset</strong></ac:inline-comment-marker></li></ol>";
        let c = crate::storage_to_markdown(storage, &opts(&[("m", "5", "")])).unwrap();
        assert_eq!(c.markdown, "1. p<!--c 5-->seudo: **unset**<!--/c 5-->\n");
        let plain = crate::storage_to_markdown(storage, &ConvertOptions::default()).unwrap();
        assert_eq!(crate::marks::strip(&c.markdown).body, plain.markdown);
    }

    #[test]
    fn a_marker_in_a_heading_and_a_table_cell() {
        let storage = "<h2>Big <ac:inline-comment-marker ac:ref=\"m\">title</ac:inline-comment-marker></h2><table><tbody><tr><th>A</th></tr><tr><td><ac:inline-comment-marker ac:ref=\"n\">cell</ac:inline-comment-marker></td></tr></tbody></table>";
        let c =
            crate::storage_to_markdown(storage, &opts(&[("m", "1", ""), ("n", "2", "")])).unwrap();
        assert!(
            c.markdown.contains("## Big <!--c 1-->title<!--/c 1-->"),
            "{}",
            c.markdown
        );
        assert!(
            c.markdown.contains("| <!--c 2-->cell<!--/c 2-->"),
            "{}",
            c.markdown
        );
    }
}

#[cfg(test)]
mod user_mention_tests {
    use crate::{ConvertOptions, UserLink};
    use std::collections::HashMap;

    fn opts_with_user() -> ConvertOptions {
        let mut users = HashMap::new();
        users.insert(
            "6cb6d404f61e0043d34f805b8eca16d6".to_string(),
            UserLink {
                display_name: "Alice Ng".into(),
                profile_url: "https://wiki.corp/display/~alice.ng".into(),
                id_attr: crate::UserIdAttr::UserKey,
                id_value: "6cb6d404f61e0043d34f805b8eca16d6".into(),
            },
        );
        ConvertOptions {
            base_url: "https://wiki.corp".into(),
            users,
            ..Default::default()
        }
    }

    const MENTION: &str = "<p>Ask <ac:link>\
        <ri:user ri:userkey=\"6cb6d404f61e0043d34f805b8eca16d6\"/>\
        </ac:link> about it.</p>";

    #[test]
    fn a_resolved_mention_becomes_a_named_profile_link() {
        let md = crate::storage_to_markdown(MENTION, &opts_with_user())
            .unwrap()
            .markdown;
        assert_eq!(
            md.trim(),
            "Ask [@Alice Ng](https://wiki.corp/display/~alice.ng) about it."
        );
        assert!(
            !md.contains("6cb6d404"),
            "the opaque key is not shown to the reader"
        );
    }

    #[test]
    fn emphasis_that_touches_punctuation_round_trips() {
        let opts = ConvertOptions::default();
        for (storage, edit) in [
            (
                "<p><strong>Note:</strong>text follows</p>",
                ("follows", "follows here"),
            ),
            (
                "<p><strong>注意：</strong>请阅读本页</p>",
                ("本页", "本页。"),
            ),
            (
                "<p>call foo<strong>(bar)</strong> twice</p>",
                ("twice", "once"),
            ),
            ("<p>a<em>(b)</em>c</p>", ("c", "cd")),
        ] {
            let md = crate::storage_to_markdown(storage, &opts).unwrap().markdown;
            let edited = md.replace(edit.0, edit.1);
            let back = crate::markdown_to_storage(&edited, &opts).unwrap();
            assert!(!back.contains('*'), "{storage} -> {md} -> {back}");
            assert!(
                back.contains("<strong>") || back.contains("<em>"),
                "{storage} -> {md} -> {back}"
            );
        }
        // Where Markdown can say it, it still does.
        let md = crate::storage_to_markdown("<p><strong>Note:</strong> text</p>", &opts).unwrap();
        assert_eq!(md.markdown.trim(), "**Note:** text");
    }

    /// An attachment's name is a file name, whatever it holds: a link to it
    /// made in Confluence survives an edit of its paragraph — `#` is not read
    /// as a fragment, `%` not as an escape.
    #[test]
    fn attachment_names_round_trip_whatever_they_hold() {
        let opts = ConvertOptions {
            attachment_dir: ".Page".into(),
            ..Default::default()
        };
        for name in [
            "report #1.txt",
            "50% done.txt",
            "a (b).txt",
            "a%20b.txt",
            "План работ.pdf",
            "x#y%z.png",
        ] {
            let link = format!(
                r#"<p>See <ac:link><ri:attachment ri:filename="{name}" /><ac:plain-text-link-body><![CDATA[file]]></ac:plain-text-link-body></ac:link> and <ac:image><ri:attachment ri:filename="{name}" /></ac:image>.</p>"#
            );
            let md = crate::storage_to_markdown(&link, &opts).unwrap().markdown;
            let back = crate::markdown_to_storage(&md.replace("See", "Read"), &opts).unwrap();
            assert_eq!(
                back.matches(&format!(r#"<ri:attachment ri:filename="{name}" />"#))
                    .count(),
                2,
                "{name}: {md} → {back}"
            );
            assert!(!back.contains("ac:anchor"), "{name}: {back}");
        }
        // Written by hand, or by an older confed: a sidecar path is a file
        // name, `#` and all.
        let back = crate::markdown_to_storage("[r](<.Page/report #1.txt>)\n", &opts).unwrap();
        assert!(
            back.contains(r#"<ri:attachment ri:filename="report #1.txt" />"#),
            "{back}"
        );
    }

    #[test]
    fn a_file_attached_to_another_page_keeps_its_block() {
        let opts = ConvertOptions {
            attachment_dir: ".Page".into(),
            ..Default::default()
        };
        for storage in [
            r#"<p><ac:image><ri:attachment ri:filename="chart.png"><ri:page ri:content-title="Team Handbook"/></ri:attachment></ac:image> caption</p>"#,
            r#"<p><ac:link><ri:attachment ri:filename="plan.pdf"><ri:page ri:content-title="Team Handbook"/></ri:attachment></ac:link> here</p>"#,
        ] {
            let md = crate::storage_to_markdown(storage, &opts).unwrap().markdown;
            assert!(md.contains("```confluence"), "{md}");
            let back = crate::markdown_to_storage(&md, &opts).unwrap();
            assert!(
                back.contains(r#"<ri:page ri:content-title="Team Handbook""#),
                "{back}"
            );
        }
        // This page's own file is a sidecar path, as before.
        let md = crate::storage_to_markdown(
            r#"<p><ac:image><ri:attachment ri:filename="own.png"/></ac:image></p>"#,
            &opts,
        )
        .unwrap()
        .markdown;
        assert_eq!(md.trim(), "![](.Page/own.png)");
    }

    #[test]
    fn a_code_sample_in_the_language_confluence_stays_a_code_sample() {
        let storage = r#"<ac:structured-macro ac:name="code"><ac:parameter ac:name="language">confluence</ac:parameter><ac:plain-text-body><![CDATA[<p>hi</p><script>x</script>]]></ac:plain-text-body></ac:structured-macro>"#;
        let opts = ConvertOptions::default();
        let base = crate::storage_to_markdown(storage, &opts).unwrap();
        assert!(
            base.markdown.contains("ac:name=\"code\""),
            "{}",
            base.markdown
        );
        let edited = base.markdown.replace("<p>hi</p>", "<p>hi there</p>");
        assert_ne!(edited, base.markdown);
        let out = crate::markdown_to_storage_patched(
            storage,
            &base.block_map,
            &base.markdown,
            &edited,
            &opts,
        )
        .unwrap();
        assert!(
            out.starts_with(r#"<ac:structured-macro ac:name="code">"#),
            "{out}"
        );
        assert!(
            out.contains("<![CDATA[<p>hi there</p><script>x</script>]]>"),
            "{out}"
        );
    }

    #[test]
    fn emphasis_right_after_emphasis_keeps_both() {
        let opts = ConvertOptions::default();
        for storage in [
            "<p><strong>a</strong><em>(bar)</em></p>",
            "<p><em>a</em><strong>b</strong></p>",
        ] {
            let md = crate::storage_to_markdown(storage, &opts).unwrap().markdown;
            assert_eq!(
                crate::markdown_to_storage(&md, &opts).unwrap().trim_end(),
                storage,
                "{md}"
            );
        }
    }

    #[test]
    fn two_code_spans_side_by_side_stay_two() {
        let opts = ConvertOptions::default();
        let storage = "<p><code>a</code><code>b*c</code></p>";
        let md = crate::storage_to_markdown(storage, &opts).unwrap().markdown;
        assert_eq!(
            crate::markdown_to_storage(&md, &opts).unwrap().trim_end(),
            storage,
            "{md}"
        );
    }

    #[test]
    fn plain_addresses_stay_text_through_an_edit() {
        let storage = "<p>Mail bob@example.com or see www.example.com today</p>";
        let opts = ConvertOptions::default();
        let base = crate::storage_to_markdown(storage, &opts).unwrap();
        let edited = base.markdown.replace("today", "soon");
        let out = crate::markdown_to_storage_patched(
            storage,
            &base.block_map,
            &base.markdown,
            &edited,
            &opts,
        )
        .unwrap();
        assert_eq!(
            out.trim_end(),
            "<p>Mail bob@example.com or see www.example.com soon</p>"
        );
        // A link written as one is still a link.
        let out = crate::markdown_to_storage("<https://example.com>\n", &opts).unwrap();
        assert!(out.contains("<a href=\"https://example.com\">"), "{out}");
    }

    #[test]
    fn a_numbered_list_keeps_its_start_through_an_edit() {
        let storage = r#"<ol start="5"><li>five</li><li>six</li></ol>"#;
        let opts = ConvertOptions::default();
        let base = crate::storage_to_markdown(storage, &opts).unwrap();
        let edited = base.markdown.replace("six", "six!");
        let out = crate::markdown_to_storage_patched(
            storage,
            &base.block_map,
            &base.markdown,
            &edited,
            &opts,
        )
        .unwrap();
        assert_eq!(
            out.trim_end(),
            r#"<ol start="5"><li>five</li><li>six!</li></ol>"#
        );
        assert_eq!(
            crate::markdown_to_storage("1. one\n", &opts).unwrap(),
            "<ol><li>one</li></ol>"
        );
    }

    #[test]
    fn a_heading_that_ends_in_a_hash_keeps_it() {
        let opts = ConvertOptions::default();
        for storage in ["<h2>Use C #</h2>", "<h2>Count ##</h2>", "<h3>#</h3>"] {
            let md = crate::storage_to_markdown(storage, &opts).unwrap().markdown;
            let back = crate::markdown_to_storage(&md, &opts).unwrap();
            assert_eq!(back, storage, "{md}");
        }
        // A hash inside a word is plain text already.
        let md = crate::storage_to_markdown("<h2>Use C#</h2>", &opts)
            .unwrap()
            .markdown;
        assert_eq!(md.trim(), "## Use C#");
    }

    #[test]
    fn an_edit_beside_a_date_keeps_the_date() {
        let storage = r#"<p>Due <time datetime="2026-08-14" /> for review</p>"#;
        let opts = ConvertOptions::default();
        let base = crate::storage_to_markdown(storage, &opts).unwrap();
        let edited = base.markdown.replace("review", "sign-off");
        assert_ne!(edited, base.markdown, "{}", base.markdown);
        let out = crate::markdown_to_storage_patched(
            storage,
            &base.block_map,
            &base.markdown,
            &edited,
            &opts,
        )
        .unwrap();
        assert!(out.contains(r#"<time datetime="2026-08-14" />"#), "{out}");
        assert!(out.contains("sign-off"), "{out}");
    }

    #[test]
    fn an_edit_beside_a_status_lozenge_keeps_the_lozenge() {
        let storage = "<table><tbody><tr><th>Task</th><th>State</th></tr><tr><td>Ship it</td>\
            <td><ac:structured-macro ac:name=\"status\"><ac:parameter ac:name=\"colour\">Green</ac:parameter>\
            <ac:parameter ac:name=\"title\">DONE</ac:parameter></ac:structured-macro></td></tr></tbody></table>";
        let opts = ConvertOptions::default();
        let base = crate::storage_to_markdown(storage, &opts).unwrap();
        let edited = base.markdown.replace("Ship it", "Ship it now");
        assert_ne!(
            edited, base.markdown,
            "the cell is editable: {}",
            base.markdown
        );
        let out = crate::markdown_to_storage_patched(
            storage,
            &base.block_map,
            &base.markdown,
            &edited,
            &opts,
        )
        .unwrap();
        assert!(out.contains("Ship it now"), "{out}");
        assert!(
            out.contains(r#"<ac:parameter ac:name="colour">Green</ac:parameter>"#),
            "{out}"
        );
        assert!(
            out.contains(r#"ac:name="status""#) && !out.contains("<strong>[DONE]"),
            "{out}"
        );
    }

    #[test]
    fn a_link_to_a_page_confed_does_not_know_keeps_its_block() {
        let storage = "<p>See <ac:link><ri:page ri:content-id=\"2002\"/>\
            <ac:plain-text-link-body><![CDATA[elsewhere]]></ac:plain-text-link-body></ac:link> now.</p>";
        let opts = ConvertOptions {
            base_url: "https://wiki.example.test".into(),
            space_key: "DOCS".into(),
            ..Default::default()
        };
        let md = crate::storage_to_markdown(storage, &opts).unwrap().markdown;
        assert!(md.contains("```confluence"), "got: {md}");
        assert!(!md.contains("display/DOCS/)"), "no link to the space: {md}");
        let back = crate::markdown_to_storage(&md, &opts).unwrap();
        assert!(back.contains(r#"ri:content-id="2002""#), "{back}");
        assert!(back.contains("elsewhere"), "{back}");
    }

    #[test]
    fn an_unresolved_mention_preserves_its_block_instead_of_guessing() {
        let md = crate::storage_to_markdown(MENTION, &ConvertOptions::default())
            .unwrap()
            .markdown;
        assert!(md.contains("```confluence"), "got: {md}");
        assert!(md.contains("ri:userkey=\"6cb6d404f61e0043d34f805b8eca16d6\""));
        assert!(
            !md.contains("display/~6cb6d404"),
            "no link to a profile that does not exist"
        );
    }

    #[test]
    fn an_edited_mention_goes_back_as_the_element_it_came_from() {
        let opts = opts_with_user();
        let edited = "Please ask [@Alice Ng](https://wiki.corp/display/~alice.ng) first.";
        let storage = crate::markdown_to_storage(edited, &opts).unwrap();

        assert!(
            storage.contains(
                r#"<ac:link><ri:user ri:userkey="6cb6d404f61e0043d34f805b8eca16d6" /></ac:link>"#
            ),
            "a mention must not degrade into a plain link: {storage}"
        );
    }

    #[test]
    fn an_account_id_mention_round_trips_through_its_own_attribute() {
        let mut users = HashMap::new();
        users.insert(
            "557058:abc".to_string(),
            UserLink {
                display_name: "Bob Kaur".into(),
                profile_url: "https://acme.atlassian.net/wiki/people/557058:abc".into(),
                id_attr: crate::UserIdAttr::AccountId,
                id_value: "557058:abc".into(),
            },
        );
        let opts = ConvertOptions {
            users,
            ..Default::default()
        };

        let storage = "<p>cc <ac:link><ri:user ri:account-id=\"557058:abc\"/></ac:link></p>";
        let md = crate::storage_to_markdown(storage, &opts).unwrap().markdown;
        assert!(md.contains("[@Bob Kaur](https://acme.atlassian.net/wiki/people/557058:abc)"));

        let back = crate::markdown_to_storage(&md, &opts).unwrap();
        assert!(
            back.contains(r#"ri:account-id="557058:abc""#),
            "got: {back}"
        );
    }

    #[test]
    fn an_explicit_link_body_still_wins_over_the_display_name() {
        let storage = "<p><ac:link><ri:user ri:userkey=\"6cb6d404f61e0043d34f805b8eca16d6\"/>\
            <ac:plain-text-link-body><![CDATA[our reviewer]]></ac:plain-text-link-body></ac:link></p>";
        let md = crate::storage_to_markdown(storage, &opts_with_user())
            .unwrap()
            .markdown;
        assert!(
            md.contains("[our reviewer](https://wiki.corp/display/~alice.ng)"),
            "got: {md}"
        );
    }
}

/// Widest column confed will pad to.
///
/// Aligning to a very long cell would push every other row out to the same
/// length, which is harder to read than leaving that column ragged — and makes
/// the diff of a one-word edit span the whole table.
const MAX_PADDED_WIDTH: usize = 60;

/// Lay a table out with its columns lined up.
///
/// Alignment is cosmetic to Markdown but not to the person reading the file, and
/// these files are read far more often in an editor than rendered.
fn format_table(cells: &[Vec<String>], width: usize) -> String {
    let widths: Vec<usize> = (0..width)
        .map(|column| {
            let widest = cells
                .iter()
                .filter_map(|row| row.get(column))
                .map(|cell| display_width(cell))
                .max()
                .unwrap_or(1);
            // Three, because the separator row is at least `---`.
            widest.clamp(3, MAX_PADDED_WIDTH)
        })
        .collect();

    let mut out = String::new();
    write_row(&mut out, &cells[0], &widths);
    out.push('|');
    for target in &widths {
        out.push_str(&format!(" {} |", "-".repeat(*target)));
    }
    out.push('\n');
    for row in &cells[1..] {
        write_row(&mut out, row, &widths);
    }
    out.trim_end().to_string()
}

fn write_row(out: &mut String, row: &[String], widths: &[usize]) {
    out.push('|');
    for (column, target) in widths.iter().enumerate() {
        let cell = row
            .get(column)
            .map(String::as_str)
            .unwrap_or(" ")
            .trim_end();
        let padding = target.saturating_sub(display_width(cell));
        out.push_str(&format!(" {cell}{} |", " ".repeat(padding)));
    }
    out.push('\n');
}

/// Columns a string occupies in a fixed-width terminal or editor, so a table
/// containing wide characters still lines up.
fn display_width(text: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(text)
}

#[cfg(test)]
mod table_layout_tests {
    use super::*;
    use crate::ConvertOptions;

    fn render(storage: &str) -> String {
        crate::storage_to_markdown(storage, &ConvertOptions::default())
            .unwrap()
            .markdown
    }

    #[test]
    fn columns_line_up() {
        let storage = "<table><tbody>\
            <tr><th>Name</th><th>Owner</th></tr>\
            <tr><td>Onboarding</td><td>HR</td></tr>\
            <tr><td>DB</td><td>Platform</td></tr>\
            </tbody></table>";

        assert_eq!(
            render(storage).trim_end(),
            "\
| Name       | Owner    |
| ---------- | -------- |
| Onboarding | HR       |
| DB         | Platform |"
        );
    }

    #[test]
    fn a_very_wide_column_is_left_ragged() {
        let long = "x".repeat(200);
        let storage = format!(
            "<table><tbody><tr><th>A</th></tr><tr><td>{long}</td></tr>\
             <tr><td>short</td></tr></tbody></table>"
        );
        let md = render(&storage);

        // The short row is padded to the cap, not out to 200 columns.
        let shortest = md.lines().map(|l| l.chars().count()).min().unwrap();
        assert!(
            shortest <= MAX_PADDED_WIDTH + 4,
            "rows blew out to {shortest} columns:\n{md}"
        );
        assert!(md.contains(&long), "the long cell is still intact");
    }

    #[test]
    fn wide_characters_are_measured_by_the_space_they_take() {
        // Each CJK character occupies two columns, so a naive char count would
        // misalign these rows against the ASCII one.
        let storage = "<table><tbody><tr><th>Key</th><th>Name</th></tr>\
            <tr><td>jp</td><td>日本語</td></tr>\
            <tr><td>en</td><td>English</td></tr></tbody></table>";
        let md = render(storage);

        let widths: Vec<usize> = md.lines().map(display_width).collect();
        assert!(
            widths.windows(2).all(|w| w[0] == w[1]),
            "every row should be the same width:\n{md}"
        );
    }

    #[test]
    fn an_empty_cell_still_holds_its_column_open() {
        let storage = "<table><tbody><tr><th>A</th><th>B</th></tr>\
            <tr><td></td><td>filled</td></tr></tbody></table>";
        let md = render(storage);
        for line in md.lines() {
            assert_eq!(line.matches('|').count(), 3, "row lost a column: {line}");
        }
    }

    #[test]
    fn the_separator_row_matches_the_column_widths() {
        let md =
            render("<table><tbody><tr><th>Column</th></tr><tr><td>v</td></tr></tbody></table>");
        let lines: Vec<&str> = md.lines().collect();
        assert_eq!(display_width(lines[0]), display_width(lines[1]));
        assert!(lines[1].contains("------"), "got {}", lines[1]);
    }

    #[test]
    fn an_aligned_table_still_parses_back_to_the_same_table() {
        let storage = "<table><tbody><tr><th>Name</th><th>Owner</th></tr>\
            <tr><td>Onboarding</td><td>HR</td></tr></tbody></table>";
        let md = render(storage);
        let back = crate::markdown_to_storage(&md, &ConvertOptions::default()).unwrap();

        assert!(back.contains("<table>"), "got {back}");
        assert!(back.contains("Onboarding"));
        // Padding is layout, not content: it must not survive into the cells.
        assert!(
            !back.contains("Onboarding "),
            "padding leaked into the cell: {back}"
        );
    }
}
