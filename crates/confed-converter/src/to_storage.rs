//! Markdown → storage format.
//!
//! Two entry points with very different risk profiles:
//!
//! * [`generate`] rewrites Markdown into storage from scratch. Everything the
//!   Markdown does not say is gone — that is fine for a new page, and it is the
//!   documented cost of *editing* a block.
//! * [`patch`] is what push actually uses. It diffs the new Markdown against the
//!   base Markdown at block granularity and copies the original storage bytes
//!   for every block that did not change, so [`generate`]'s lossiness is
//!   confined to blocks the user actually touched.

use comrak::nodes::{AstNode, ListType, NodeTableRow, NodeTaskItem, NodeValue};
use comrak::Arena;
use similar::{capture_diff_slices, Algorithm, DiffOp};

use crate::blockmap::{hash_text, slice_lines, BlockKind, BlockMap};
use crate::dom;
use crate::error::{ConvertError, ConvertResult};
use crate::macros;
use crate::marks::{self, MarkId, Marker};
use crate::mdblock;
use crate::ConvertOptions;
use std::cell::RefCell;

/// The fence language that marks a block of verbatim storage format.
pub const PRESERVED_LANG: &str = "confluence";

pub fn generate(markdown: &str, opts: &ConvertOptions) -> ConvertResult<String> {
    let body = generate_at(markdown, opts, 0, 0)?;
    dom::check_well_formed(&body)
        .map_err(|e| ConvertError::Generate(format!("generated body is not well-formed: {e}")))?;
    Ok(body)
}

/// `line_offset` shifts reported line numbers so errors inside a single patched
/// block still point at the right line of the whole document.
///
/// `nesting` counts the calls this one is inside: an HTML block — a
/// `<details>` holding another — is converted by calling back here, and a
/// page nested deep enough that way would overflow the stack.
fn generate_at(
    markdown: &str,
    opts: &ConvertOptions,
    line_offset: usize,
    nesting: usize,
) -> ConvertResult<String> {
    if nesting > dom::MAX_DEPTH {
        return Err(ConvertError::Generate(format!(
            "line {}: HTML blocks nest more than {} levels deep here, which confed does not \
             write",
            line_offset + 1,
            dom::MAX_DEPTH
        )));
    }
    // A user may have written an inline comment mark at the start of a line,
    // where CommonMark would read it as an HTML block; the same repair the
    // renderer applies keeps it a paragraph.
    let markdown = marks::normalize_line_starts(markdown);
    let arena = Arena::new();
    let root = mdblock::parse(&arena, &markdown);
    let g = Generator {
        opts,
        line_offset,
        nesting,
        open_marks: RefCell::new(Vec::new()),
        source: markdown.clone(),
    };
    let mut out = String::new();
    // Checked block by block, so a failure names the Markdown line that
    // caused it rather than a byte offset into storage nobody has seen.
    for group in mdblock::groups(root, &markdown) {
        let block = group[0];
        // Generating recurses through the block; one nested past what any page
        // needs would overflow the stack, so it is refused first.
        if group.iter().any(|b| depth_of(b) > dom::MAX_DEPTH) {
            let line = block.data.borrow().sourcepos.start.line + line_offset;
            return Err(ConvertError::Generate(format!(
                "line {line}: this block nests more than {} levels deep (quotes, lists or \
                 emphasis inside one another), which confed does not write",
                dom::MAX_DEPTH
            )));
        }
        let start = out.len();
        if group.len() > 1 {
            // A `<details>` with blank lines inside: one expand.
            g.html_block(mdblock::group_text(&group, &markdown).trim_end(), &mut out)?;
        } else {
            g.block(block, &mut out)?;
        }
        if let Err(detail) = dom::check_well_formed(&out[start..]) {
            let line = block.data.borrow().sourcepos.start.line + line_offset;
            return Err(ConvertError::Generate(format!(
                "line {line}: the storage written for this block is not well-formed ({detail})"
            )));
        }
        // XML 1.0 has no place for most control characters: the server would
        // refuse the whole body, naming no line. Said here, with the line.
        if let Some(c) = out[start..].chars().find(|c| forbidden_in_xml(*c)) {
            let line = block.data.borrow().sourcepos.start.line + line_offset;
            return Err(ConvertError::Generate(format!(
                "line {line}: the character U+{:04X} cannot be stored in a Confluence page; \
                 remove it",
                c as u32
            )));
        }
    }
    // A mark cannot open a line, so one meant to cover a line's first word
    // is written a character in (`s<!--c 7-->econd`). Its marker goes where
    // the mark means, before that character.
    let stripped = marks::strip(&markdown);
    for mark in &stripped.marks {
        let MarkId::Comment(id) = &mark.id else {
            continue;
        };
        if marks::intended_start(&stripped.body, mark.start) == mark.start {
            continue;
        }
        if let Some(r) = opts.marker_ref_for(id) {
            out = step_opener_back(&out, r);
        }
    }
    Ok(out)
}

/// Move the first opener of marker `r` in `storage` back over the one unit of
/// text before it: a character, an entity, or a whole element (a code span,
/// an image). Nothing moves past an opening tag — the opener is already at
/// the start of its element's text.
fn step_opener_back(storage: &str, r: &str) -> String {
    let opener = marker_open(r);
    let Some(at) = storage.find(&opener) else {
        return storage.to_string();
    };
    let before = &storage[..at];
    let unit_start = if before.ends_with('>') {
        let Some(tag) = before.rfind('<') else {
            return storage.to_string();
        };
        match before[tag..].strip_prefix("</") {
            Some(closing) => {
                let name = closing.trim_end_matches('>');
                match before[..tag].rfind(&format!("<{name}")) {
                    Some(open) => open,
                    None => return storage.to_string(),
                }
            }
            None if before.ends_with("/>") => tag,
            None => return storage.to_string(),
        }
    } else if let Some(amp) = before
        .ends_with(';')
        .then(|| before.rfind('&'))
        .flatten()
        .filter(|amp| before.len() - amp <= 33 && !before[*amp..].contains(char::is_whitespace))
    {
        amp
    } else {
        match before.char_indices().next_back() {
            Some((i, _)) => i,
            None => return storage.to_string(),
        }
    };
    format!(
        "{}{opener}{}{}",
        &storage[..unit_start],
        &storage[unit_start..at],
        &storage[at + opener.len()..]
    )
}

struct Generator<'a> {
    opts: &'a ConvertOptions,
    line_offset: usize,
    /// See [`generate_at`].
    nesting: usize,
    /// Marker refs of the inline comment marks currently open, in opening
    /// order. Storage markers must nest, so an open mark is closed before any
    /// element boundary and reopened after it — the same fragmenting Confluence
    /// does itself.
    open_marks: RefCell<Vec<String>>,
    /// The Markdown being converted, for what the tree does not keep: whether
    /// a task item's box was written as a box.
    source: String,
}

fn marker_open(r: &str) -> String {
    format!(
        r#"<ac:inline-comment-marker ac:ref="{}">"#,
        dom::escape_attr(r)
    )
}

const MARKER_CLOSE: &str = "</ac:inline-comment-marker>";

impl<'a> Generator<'a> {
    fn blocks(&self, parent: &'a AstNode<'a>, out: &mut String) -> ConvertResult<()> {
        for child in parent.children() {
            self.block(child, out)?;
        }
        Ok(())
    }

    fn block(&self, node: &'a AstNode<'a>, out: &mut String) -> ConvertResult<()> {
        let data = node.data.borrow();
        let line = data.sourcepos.start.line + self.line_offset;
        match &data.value {
            NodeValue::Document => self.blocks(node, out)?,
            NodeValue::Paragraph => {
                out.push_str("<p>");
                self.inline_run(node, out)?;
                out.push_str("</p>");
            }
            NodeValue::Heading(h) => {
                let level = h.level.clamp(1, 6);
                out.push_str(&format!("<h{level}>"));
                self.inline_run(node, out)?;
                out.push_str(&format!("</h{level}>"));
            }
            NodeValue::ThematicBreak(_) => out.push_str("<hr />"),
            NodeValue::CodeBlock(c) => {
                let info = c.info.trim();
                if info == PRESERVED_LANG {
                    // The lossless path: the user's bytes go up untouched. The
                    // only thing standing between a mangled edit and a corrupted
                    // page is this check.
                    let raw = c.literal.strip_suffix('\n').unwrap_or(&c.literal);
                    dom::check_well_formed(raw)
                        .map_err(|detail| ConvertError::InvalidPreservedBlock { line, detail })?;
                    out.push_str(raw);
                } else {
                    let lang = info.split_whitespace().next().unwrap_or("");
                    out.push_str(r#"<ac:structured-macro ac:name="code" ac:schema-version="1">"#);
                    if !lang.is_empty() {
                        out.push_str(&format!(
                            r#"<ac:parameter ac:name="language">{}</ac:parameter>"#,
                            dom::escape_text(lang)
                        ));
                    }
                    out.push_str("<ac:plain-text-body>");
                    out.push_str(&cdata(c.literal.strip_suffix('\n').unwrap_or(&c.literal)));
                    out.push_str("</ac:plain-text-body></ac:structured-macro>");
                }
            }
            NodeValue::List(l) => {
                let is_tasks = node.children().any(|c| self.is_task(c));
                if is_tasks {
                    out.push_str("<ac:task-list>");
                    for item in node.children() {
                        self.task(item, out)?;
                    }
                    out.push_str("</ac:task-list>");
                } else {
                    // A numbered list that does not start at 1 keeps its start.
                    let open = match l.list_type {
                        ListType::Ordered if l.start != 1 => format!(r#"<ol start="{}">"#, l.start),
                        ListType::Ordered => "<ol>".to_string(),
                        _ => "<ul>".to_string(),
                    };
                    let close = if matches!(l.list_type, ListType::Ordered) {
                        "</ol>"
                    } else {
                        "</ul>"
                    };
                    out.push_str(&open);
                    for item in node.children() {
                        self.item(item, out)?;
                    }
                    out.push_str(close);
                }
            }
            NodeValue::Item(_) | NodeValue::TaskItem(_) => self.item(node, out)?,
            NodeValue::BlockQuote => {
                out.push_str("<blockquote>");
                self.blocks(node, out)?;
                out.push_str("</blockquote>");
            }
            NodeValue::Alert(a) => {
                let name = macros::alert_to_admonition(&format!("{:?}", a.alert_type));
                self.admonition(node, name, a.title.clone(), out)?;
            }
            NodeValue::Table(_) => self.table(node, out)?,
            NodeValue::HtmlBlock(h) => self.html_block(h.literal.trim_end(), out)?,
            // Anything else (footnotes, description lists, math…) is not
            // reachable with our parser options; render its text rather than
            // dropping it.
            _ => {
                out.push_str("<p>");
                self.inline_run(node, out)?;
                out.push_str("</p>");
            }
        }
        Ok(())
    }

    fn item(&self, node: &'a AstNode<'a>, out: &mut String) -> ConvertResult<()> {
        out.push_str("<li>");
        // A box the parser took although it was escaped, `- \[x\] text`, is
        // the item's text: put back what the parser took away.
        if let NodeValue::TaskItem(ref state) = node.data.borrow().value {
            let mark = state.symbol.unwrap_or(' ');
            out.push_str(&format!("[{}] ", dom::escape_text(&mark.to_string())));
        }
        self.item_content(node, out)?;
        out.push_str("</li>");
        Ok(())
    }

    /// Is `item` a task, as its source line says? The parser counts `- \[x\]`
    /// as a checked box as well as `- [x]`; only an unescaped box makes one.
    fn is_task(&self, item: &'a AstNode<'a>) -> bool {
        let data = item.data.borrow();
        if !matches!(data.value, NodeValue::TaskItem(_)) {
            return false;
        }
        let pos = data.sourcepos.start;
        let Some(line) = self.source.lines().nth(pos.line.saturating_sub(1)) else {
            return true;
        };
        let rest = line.get(pos.column.saturating_sub(1)..).unwrap_or(line);
        let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        let rest = rest
            .strip_prefix(['-', '*', '+', '.', ')'])
            .unwrap_or(rest)
            .trim_start();
        rest.starts_with('[')
    }

    /// A list item holding one paragraph is written inline, the way Confluence
    /// writes its own lists; anything richer keeps its block structure.
    fn item_content(&self, node: &'a AstNode<'a>, out: &mut String) -> ConvertResult<()> {
        let children: Vec<_> = node.children().collect();
        let single_para =
            children.len() == 1 && matches!(children[0].data.borrow().value, NodeValue::Paragraph);
        if single_para {
            self.inline_run(children[0], out)?;
            return Ok(());
        }
        // A lone line CommonMark took for an HTML block (`- </u>`) that is not
        // markup after all goes up as the item's text, as a paragraph would —
        // not wrapped in a `<p>` the next round trip would take away.
        if let [only] = children.as_slice() {
            if let NodeValue::HtmlBlock(h) = &only.data.borrow().value {
                let literal = h.literal.trim_end();
                if dom::check_well_formed(literal).is_err() {
                    let text = self.as_markdown(literal)?;
                    // One paragraph is the item's text, unwrapped as any
                    // single paragraph in an item is.
                    match text
                        .strip_prefix("<p>")
                        .and_then(|t| t.strip_suffix("</p>"))
                    {
                        Some(inner) if !inner.contains("<p>") => out.push_str(inner),
                        _ => out.push_str(&text),
                    }
                    return Ok(());
                }
            }
        }
        for (i, child) in children.iter().enumerate() {
            let is_para = matches!(child.data.borrow().value, NodeValue::Paragraph);
            if is_para && i == 0 {
                self.inline_run(child, out)?;
            } else {
                self.block(child, out)?;
            }
        }
        Ok(())
    }

    fn task(&self, node: &'a AstNode<'a>, out: &mut String) -> ConvertResult<()> {
        let done = matches!(
            node.data.borrow().value,
            NodeValue::TaskItem(NodeTaskItem {
                symbol: Some(_),
                ..
            })
        );
        out.push_str("<ac:task><ac:task-status>");
        out.push_str(if done { "complete" } else { "incomplete" });
        out.push_str("</ac:task-status><ac:task-body>");
        self.item_content(node, out)?;
        out.push_str("</ac:task-body></ac:task>");
        Ok(())
    }

    fn admonition(
        &self,
        node: &'a AstNode<'a>,
        name: &str,
        explicit_title: Option<String>,
        out: &mut String,
    ) -> ConvertResult<()> {
        let children: Vec<&'a AstNode<'a>> = node.children().collect();
        // The title is the alert line's, `> [!NOTE] Title`. A first paragraph
        // that is all bold is body text: taken for the title, a panel whose
        // body is one bold paragraph would lose its body.
        let title = explicit_title;
        out.push_str(&format!(
            r#"<ac:structured-macro ac:name="{}" ac:schema-version="1">"#,
            dom::escape_attr(name)
        ));
        if let Some(t) = title {
            if !t.trim().is_empty() {
                out.push_str(&format!(
                    r#"<ac:parameter ac:name="title">{}</ac:parameter>"#,
                    dom::escape_text(t.trim())
                ));
            }
        }
        out.push_str("<ac:rich-text-body>");
        for child in children {
            self.block(child, out)?;
        }
        out.push_str("</ac:rich-text-body></ac:structured-macro>");
        Ok(())
    }

    fn table(&self, node: &'a AstNode<'a>, out: &mut String) -> ConvertResult<()> {
        out.push_str("<table><tbody>");
        for row in node.children() {
            let header = matches!(
                row.data.borrow().value,
                NodeValue::TableRow(NodeTableRow { header: true, .. })
            );
            out.push_str("<tr>");
            for cell in row.children() {
                let tag = if header { "th" } else { "td" };
                out.push_str(&format!("<{tag}><p>"));
                self.inline_run(cell, out)?;
                out.push_str(&format!("</p></{tag}>"));
            }
            out.push_str("</tr>");
        }
        out.push_str("</tbody></table>");
        Ok(())
    }

    fn html_block(&self, literal: &str, out: &mut String) -> ConvertResult<()> {
        // A line that is only inline comment marks (a closer left alone on a
        // line) is layer, not content.
        if literal.trim_start().starts_with("<!--")
            && marks::parse_marker(first_comment(literal)).is_some()
        {
            let stripped = marks::strip(literal);
            if !stripped.body.trim().is_empty() {
                out.push_str(&generate_at(
                    &stripped.body,
                    self.opts,
                    self.line_offset,
                    self.nesting + 1,
                )?);
            }
            return Ok(());
        }
        if literal.contains("confed:toc") {
            out.push_str(r#"<ac:structured-macro ac:name="toc" ac:schema-version="1" />"#);
            return Ok(());
        }
        if let Some((title, body)) = split_details(literal) {
            out.push_str(r#"<ac:structured-macro ac:name="expand" ac:schema-version="1">"#);
            let title = dom::unescape(&title);
            if !title.trim().is_empty() && title.trim() != "Details" {
                out.push_str(&format!(
                    r#"<ac:parameter ac:name="title">{}</ac:parameter>"#,
                    dom::escape_text(title.trim())
                ));
            }
            out.push_str("<ac:rich-text-body>");
            out.push_str(&generate_at(
                &format!("{}\n", body.trim()),
                self.opts,
                self.line_offset,
                self.nesting + 1,
            )?);
            out.push_str("</ac:rich-text-body></ac:structured-macro>");
            return Ok(());
        }
        // Hand-written HTML: pass it through when it is well-formed. Otherwise
        // it was never markup — lines that only looked like tags — so it is
        // read again as the Markdown it is, with the `<` that starts each line
        // escaped so no line of it can start an HTML block again. Its stray
        // tags become text, and the Markdown on the lines CommonMark swept in
        // with it is not lost.
        match dom::check_well_formed(literal) {
            Ok(()) => out.push_str(literal),
            Err(_) => out.push_str(&self.as_markdown(literal)?),
        }
        Ok(())
    }

    /// [`Self::html_block`]'s fallback: `literal` read as Markdown.
    ///
    /// Every line is escaped, not only the first: a line such as `<div>` can
    /// start an HTML block of its own, which would come back here one level
    /// deeper — once per line, until the stack runs out.
    fn as_markdown(&self, literal: &str) -> ConvertResult<String> {
        let mut escaped = String::with_capacity(literal.len() + 16);
        for line in literal.split_inclusive('\n') {
            let body = line.trim_start_matches(' ');
            let indent = &line[..line.len() - body.len()];
            escaped.push_str(indent);
            if body.starts_with('<') {
                escaped.push('\\');
            }
            escaped.push_str(body);
        }
        escaped.push('\n');
        generate_at(&escaped, self.opts, self.line_offset, self.nesting + 1)
    }

    // -- inline ------------------------------------------------------------

    fn inlines(&self, parent: &'a AstNode<'a>, out: &mut String) -> ConvertResult<()> {
        let children: Vec<_> = parent.children().collect();
        let as_text = unbalanced_html(&children);
        for (i, child) in children.into_iter().enumerate() {
            if as_text[i] {
                if let NodeValue::HtmlInline(h) = &child.data.borrow().value {
                    out.push_str(&dom::escape_text(h));
                }
                continue;
            }
            self.inline(child, out)?;
        }
        Ok(())
    }

    /// The inline content of one block. A mark still open at the end is closed
    /// here: markers never cross a block boundary in storage.
    fn inline_run(&self, parent: &'a AstNode<'a>, out: &mut String) -> ConvertResult<()> {
        self.inlines(parent, out)?;
        let open = std::mem::take(&mut *self.open_marks.borrow_mut());
        for r in open.iter().rev() {
            emit_marker_close(out, r);
        }
        Ok(())
    }

    /// Wrap `node`'s inline children in `open_tag`/`close_tag`, keeping every
    /// open comment marker properly nested around the element.
    fn wrapped(
        &self,
        node: &'a AstNode<'a>,
        open_tag: &str,
        close_tag: &str,
        out: &mut String,
    ) -> ConvertResult<()> {
        let outer = self.open_marks.borrow().clone();
        for r in outer.iter().rev() {
            emit_marker_close(out, r);
        }
        out.push_str(open_tag);
        for r in &outer {
            out.push_str(&marker_open(r));
        }
        self.inlines(node, out)?;
        let inner = self.open_marks.borrow().clone();
        for r in inner.iter().rev() {
            emit_marker_close(out, r);
        }
        out.push_str(close_tag);
        for r in &inner {
            out.push_str(&marker_open(r));
        }
        Ok(())
    }

    fn mark(&self, html: &str, out: &mut String) {
        match marks::parse_marker(html.trim()) {
            Some(Marker::Open {
                id: MarkId::Comment(id),
                ..
            }) => {
                if let Some(r) = self.opts.marker_ref_for(&id) {
                    out.push_str(&marker_open(r));
                    self.open_marks.borrow_mut().push(r.to_string());
                }
            }
            Some(Marker::Close {
                id: MarkId::Comment(id),
            }) => {
                let Some(r) = self.opts.marker_ref_for(&id) else {
                    return;
                };
                let mut open = self.open_marks.borrow_mut();
                let Some(pos) = open.iter().rposition(|o| o == r) else {
                    return;
                };
                // Close whatever opened after it, close it, reopen the rest.
                let inner: Vec<String> = open.drain(pos + 1..).collect();
                for i in inner.iter().rev() {
                    emit_marker_close(out, i);
                }
                open.pop();
                emit_marker_close(out, r);
                for i in inner {
                    out.push_str(&marker_open(&i));
                    open.push(i);
                }
            }
            // Drafts are created through the API, never written into storage.
            Some(_) | None => {}
        }
    }

    fn inline(&self, node: &'a AstNode<'a>, out: &mut String) -> ConvertResult<()> {
        let data = node.data.borrow();
        match &data.value {
            NodeValue::Text(t) => out.push_str(&dom::escape_text(t)),
            NodeValue::SoftBreak => out.push(' '),
            NodeValue::LineBreak => out.push_str("<br />"),
            NodeValue::Code(c) => {
                out.push_str("<code>");
                out.push_str(&dom::escape_text(&c.literal));
                out.push_str("</code>");
            }
            // An inline comment mark becomes the marker Confluence attaches
            // the thread to.
            NodeValue::HtmlInline(h) if marks::parse_marker(h.trim()).is_some() => {
                self.mark(h, out);
            }
            // `<u>`, `<sub>`, `<sup>` come back through here; they are already
            // storage-legal XHTML.
            NodeValue::HtmlInline(h) => match html_tag(h) {
                // Storage is XML: a bare `<br>` is written the way it closes.
                HtmlTag::Open(name) if dom::is_void(&name) => {
                    let inner = h.trim_end_matches('>').trim_end();
                    out.push_str(inner);
                    out.push_str(" />");
                }
                HtmlTag::Close(name) if dom::is_void(&name) => {}
                _ => out.push_str(h),
            },
            NodeValue::Strong(_) => self.wrapped(node, "<strong>", "</strong>", out)?,
            NodeValue::Emph(_) => self.wrapped(node, "<em>", "</em>", out)?,
            NodeValue::Strikethrough(_) => self.wrapped(node, "<del>", "</del>", out)?,
            NodeValue::Link(l) => {
                let outer = self.open_marks.borrow().clone();
                for r in outer.iter().rev() {
                    emit_marker_close(out, r);
                }
                let mut label = String::new();
                for r in &outer {
                    label.push_str(&marker_open(r));
                }
                self.inlines(node, &mut label)?;
                let inner = self.open_marks.borrow().clone();
                for r in inner.iter().rev() {
                    emit_marker_close(&mut label, r);
                }
                out.push_str(&self.titled_link(&l.url, &l.title, &label));
                for r in &inner {
                    out.push_str(&marker_open(r));
                }
            }
            NodeValue::Image(l) => {
                // Alt text is an attribute: marks in it have nowhere to go.
                let saved = self.open_marks.borrow().clone();
                let mut alt = String::new();
                self.inlines(node, &mut alt)?;
                *self.open_marks.borrow_mut() = saved;
                out.push_str(&self.image(&l.url, &alt, &l.title));
            }
            NodeValue::Escaped => self.inlines(node, out)?,
            NodeValue::Paragraph => self.inlines(node, out)?,
            _ => self.inlines(node, out)?,
        }
        Ok(())
    }

    fn link(&self, url: &str, label: &str) -> String {
        let url = unwrap_destination(url);

        // A link into this page's sidecar is a link to an attachment, and the
        // rest of its path is a file name: a `#` in it is part of the name, not
        // a fragment. Left as a plain <a href> it would be a dead relative link
        // once the page is back in Confluence. Only paths that really are
        // inside the sidecar count — a bare `Other.md` is a page, not a file.
        if let Some(file) = self.sidecar_filename(&url) {
            let file = percent_decoded(&file).unwrap_or(file);
            let body = if label.contains('<') {
                format!("<ac:link-body>{label}</ac:link-body>")
            } else {
                format!(
                    "<ac:plain-text-link-body>{}</ac:plain-text-link-body>",
                    cdata_text(label)
                )
            };
            return format!(
                r#"<ac:link><ri:attachment ri:filename="{}" />{body}</ac:link>"#,
                dom::escape_attr(&file)
            );
        }

        // `Page.md#Section` and `#Section`: the anchor is not part of what the
        // link points at. Split off, it goes back as `ac:anchor` on the page
        // link — or on a link within this page.
        if let Some((target, fragment)) = url.split_once('#') {
            let anchor = fragment.replace("%20", " ").replace("%25", "%");
            if !anchor.is_empty() {
                if target.is_empty() {
                    return format!(
                        r#"<ac:link ac:anchor="{}">{}</ac:link>"#,
                        dom::escape_attr(&anchor),
                        link_body(label)
                    );
                }
                let linked = self.link(target, label);
                if let Some(rest) = linked.strip_prefix("<ac:link>") {
                    return format!(
                        r#"<ac:link ac:anchor="{}">{rest}"#,
                        dom::escape_attr(&anchor)
                    );
                }
            }
        }

        // `[@Name](user:<key>)` names somebody directly — the way to write a
        // mention of someone confed has not resolved yet (`confed user search`
        // gives the key). `user:account-id=…` and `user:username=…` say which
        // attribute; a bare key is matched against known people, else a userkey.
        if let Some(id) = url.strip_prefix("user:") {
            let named = id.split_once('=').and_then(|(attr, value)| {
                crate::UserIdAttr::parse(attr).map(|attr| (attr, value.to_string()))
            });
            let (attr, value) = match named {
                Some(named) => named,
                None => match self.opts.users.values().find(|u| u.id_value == id) {
                    Some(user) => (user.id_attr, id.to_string()),
                    None => (crate::UserIdAttr::UserKey, id.to_string()),
                },
            };
            return format!(
                r#"<ac:link><ri:user ri:{attr}="{}" /></ac:link>"#,
                dom::escape_attr(&value)
            );
        }

        // A link to somebody's profile is a mention, and goes back as the
        // element it came from — identified the way this site identifies people.
        if let Some(user) = self.opts.users.values().find(|u| u.profile_url == url) {
            return format!(
                r#"<ac:link><ri:user ri:{}="{}" /></ac:link>"#,
                user.id_attr,
                dom::escape_attr(&user.id_value)
            );
        }

        // Markdown editors percent-encode a path with a space in it
        // (`Team%20Handbook/…`); the angle-bracket form spells it as it is.
        // Both name the same file.
        let decoded = percent_decoded(&url);
        let target = self.opts.link_targets.get(url.as_str()).or_else(|| {
            decoded
                .as_deref()
                .and_then(|d| self.opts.link_targets.get(d))
        });
        if let Some(target) = target {
            return match target {
                crate::PageTarget::Title(title) => page_link_by_title(title, None, label),
                crate::PageTarget::Id(id) => match self.opts.page_titles.get(id) {
                    Some(title) => page_link_by_title(title, None, label),
                    None => format!(
                        r#"<ac:link><ri:page ri:content-id="{}" />{}</ac:link>"#,
                        dom::escape_attr(id),
                        link_body(label)
                    ),
                },
            };
        }

        // `…/display/KEY/Title` is a page by title — another space's, or one of
        // this space's that is not in the workspace. It goes back as a page
        // link, which is what the reader saw, not a hard-coded URL.
        if let Some((space, title)) = display_url(&self.opts.base_url, &url) {
            let other = (space != self.opts.space_key).then_some(space.as_str());
            return page_link_by_title(&title, other, label);
        }

        format!(r#"<a href="{}">{}</a>"#, dom::escape_attr(&url), label)
    }

    /// A link with a Markdown title: a plain `<a>` takes it as `title`;
    /// page and attachment links have nowhere to keep it.
    fn titled_link(&self, url: &str, title: &str, label: &str) -> String {
        let link = self.link(url, label);
        if title.trim().is_empty() || !link.starts_with("<a href=\"") {
            return link;
        }
        match link.find('>') {
            Some(end) => {
                format!(
                    r#"{} title="{}"{}"#,
                    &link[..end],
                    dom::escape_attr(title),
                    &link[end..]
                )
            }
            None => link,
        }
    }

    fn image(&self, url: &str, alt: &str, title: &str) -> String {
        let url = unwrap_destination(url);
        let mut alt_attr = if alt.trim().is_empty() {
            String::new()
        } else {
            format!(r#" ac:alt="{}""#, dom::escape_attr(&strip_tags(alt)))
        };
        if !title.trim().is_empty() {
            alt_attr.push_str(&format!(r#" ac:title="{}""#, dom::escape_attr(title)));
        }
        match self
            .attachment_filename(&url)
            .map(|f| percent_decoded(&f).unwrap_or(f))
        {
            Some(file) => format!(
                r#"<ac:image{alt_attr}><ri:attachment ri:filename="{}" /></ac:image>"#,
                dom::escape_attr(&file)
            ),
            None => format!(
                r#"<ac:image{alt_attr}><ri:url ri:value="{}" /></ac:image>"#,
                dom::escape_attr(&url)
            ),
        }
    }

    /// A path inside this page's sidecar directory, and nothing else.
    ///
    /// Stricter than [`attachment_filename`](Self::attachment_filename), which
    /// also accepts a bare filename. That leniency is right for an image — a
    /// bare name can only be a file — but wrong for a link, where a bare name is
    /// far more likely to be a page.
    fn sidecar_filename(&self, url: &str) -> Option<String> {
        if url.contains("://") {
            return None;
        }
        let dir = self.opts.attachment_dir.trim_end_matches('/');
        if dir.is_empty() {
            return None;
        }
        url.strip_prefix(&format!("{dir}/")).map(str::to_string)
    }

    /// An image whose path points into this page's sidecar directory is an
    /// attachment; anything else is an external URL.
    fn attachment_filename(&self, url: &str) -> Option<String> {
        if url.contains("://") {
            return None;
        }
        let dir = self.opts.attachment_dir.trim_end_matches('/');
        if !dir.is_empty() {
            if let Some(rest) = url.strip_prefix(&format!("{dir}/")) {
                return Some(rest.to_string());
            }
            return None;
        }
        // No sidecar configured: a bare filename is still an attachment.
        if url.contains('/') {
            None
        } else {
            Some(url.to_string())
        }
    }
}

// ---------------------------------------------------------------------------
// Patching
// ---------------------------------------------------------------------------

pub fn patch(
    base_storage: &str,
    base_map: &BlockMap,
    base_markdown: &str,
    new_markdown: &str,
    opts: &ConvertOptions,
) -> ConvertResult<String> {
    Ok(patch_recording(base_storage, base_map, base_markdown, new_markdown, opts)?.0)
}

/// A stretch of a patched body that was regenerated: from which base blocks,
/// at which line of the new Markdown, and where in the body.
struct Regenerated {
    old_index: usize,
    old_len: usize,
    line: usize,
    span: (usize, usize),
}

/// [`patch`], also saying which stretches of the body it regenerated.
fn patch_recording(
    base_storage: &str,
    base_map: &BlockMap,
    base_markdown: &str,
    new_markdown: &str,
    opts: &ConvertOptions,
) -> ConvertResult<(String, Vec<Regenerated>)> {
    check_map_matches(base_storage, base_map, base_markdown)?;

    // Marks keep every line count, so the repair cannot move a block.
    let new_markdown = &marks::normalize_line_starts(new_markdown);
    let new_ranges = mdblock::split_blocks(new_markdown);
    // From the base Markdown, which the map was just checked against: a map an
    // older confed recorded holds hashes of another kind.
    let base_hashes: Vec<String> = base_map
        .blocks
        .iter()
        .map(|b| hash_text(&slice_lines(base_markdown, b.md_span.0, b.md_span.1)))
        .collect();
    let new_texts: Vec<String> = new_ranges
        .iter()
        .map(|(s, e)| slice_lines(new_markdown, *s, *e))
        .collect();
    let new_hashes: Vec<String> = new_texts.iter().map(|t| hash_text(t)).collect();

    // Everything before the first block (a stray comment, indentation) is not
    // owned by any block, so it rides along at the front.
    // With no blocks at all — a page of nothing but spacer paragraphs — the
    // whole body is unowned, and kept.
    let prefix = match base_map.blocks.first() {
        Some(b) => &base_storage[..b.storage_span.0],
        None => base_storage,
    };
    let mut out = String::with_capacity(base_storage.len());
    out.push_str(prefix);

    let ops = capture_diff_slices(Algorithm::RawMyers, &base_hashes, &new_hashes);
    // The base bytes of the blocks an edit replaces, for what a regenerated
    // block takes back from them (its emoticons).
    let base_of = |old_index: usize, old_len: usize| -> &str {
        match (
            base_map.blocks.get(old_index),
            base_map.blocks.get(old_index + old_len - 1),
        ) {
            (Some(first), Some(last)) if old_len > 0 => {
                &base_storage[first.storage_span.0..last.storage_span.1.max(first.storage_span.0)]
            }
            _ => "",
        }
    };
    let mut deleted: Option<(usize, usize)> = None;
    let mut regenerated: Vec<Regenerated> = Vec::new();
    for op in ops {
        let start = out.len();
        let new_line = match op {
            DiffOp::Replace { new_index, .. } | DiffOp::Insert { new_index, .. } => {
                new_ranges.get(new_index).map_or(1, |r| r.0 + 1)
            }
            _ => 1,
        };
        let replaced = match op {
            DiffOp::Replace {
                old_index, old_len, ..
            } => Some((old_index, old_len)),
            DiffOp::Insert { .. } => deleted.take(),
            _ => None,
        };
        match op {
            DiffOp::Equal { old_index, len, .. } => {
                deleted = None;
                for i in old_index..old_index + len {
                    out.push_str(verbatim_with_gap(base_storage, base_map, i));
                }
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => {
                deleted = Some((old_index, old_len));
                // The tags between a deleted block and the next — a layout
                // section ending — still close what they close.
                for i in old_index..old_index + old_len {
                    out.push_str(structural_gap(base_storage, base_map, i));
                }
            }
            DiffOp::Insert {
                new_index, new_len, ..
            } => {
                self_generate(&new_texts, &new_ranges, new_index, new_len, opts, &mut out)?;
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                // One table, list or task list edited in place: its unchanged
                // rows or items keep their bytes, and only the edited ones are
                // regenerated — a one-word fix in a cell does not rewrite the
                // table, and what Markdown cannot spell survives in the rest.
                let inside = (old_len == 1 && new_len == 1)
                    .then(|| {
                        let block = &base_map.blocks[old_index];
                        let raw = &base_storage[block.storage_span.0..block.storage_span.1];
                        let base_text =
                            slice_lines(base_markdown, block.md_span.0, block.md_span.1);
                        patch_inside(
                            block.kind,
                            raw,
                            &base_text,
                            &new_texts[new_index],
                            new_ranges[new_index].0,
                            opts,
                        )
                    })
                    .flatten();
                match inside {
                    Some(patched) => {
                        out.push_str(&patched);
                        let (_, end) = base_map.blocks[old_index].storage_span;
                        let gap_end = base_map
                            .blocks
                            .get(old_index + 1)
                            .map(|b| b.storage_span.0)
                            .unwrap_or(base_storage.len());
                        out.push_str(&base_storage[end..gap_end.max(end)]);
                    }
                    None => {
                        self_generate(&new_texts, &new_ranges, new_index, new_len, opts, &mut out)?;
                        for i in old_index..old_index + old_len {
                            out.push_str(structural_gap(base_storage, base_map, i));
                        }
                    }
                }
            }
        }
        if let Some((old_index, old_len)) = replaced {
            let generated = out.split_off(start);
            let base = base_of(old_index, old_len);
            let restored = restore_cards(base, &restore_emoticons(base, &generated));
            out.push_str(&restore_container_level(base, &restored));
            regenerated.push(Regenerated {
                old_index,
                old_len,
                line: new_line,
                span: (start, out.len()),
            });
        }
    }

    // No trimming: with every block unchanged, `prefix + Σ(span + gap)` is the
    // base document byte for byte, and that identity is a tested guarantee.
    let body = out;
    dom::check_well_formed(&body)
        .map_err(|e| ConvertError::Generate(format!("patched body is not well-formed: {e}")))?;
    Ok((body, regenerated))
}

/// What regenerating a block will drop, for one block an edit regenerates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loss {
    /// 1-based line of the edited block in the new Markdown.
    pub line: usize,
    /// What its base storage holds that Markdown has no spelling for, each
    /// named once: `text colour or font`, `styling on <td>`, `column widths`…
    pub what: Vec<String>,
}

/// The blocks a patch from `base_markdown` to `new_markdown` will regenerate,
/// with what each one's base storage holds that the regenerated block will
/// not: what `push --dry-run` warns of. Blocks copied verbatim lose nothing,
/// and a block whose base has nothing lossy is not listed.
pub fn patch_losses(
    base_storage: &str,
    base_map: &BlockMap,
    base_markdown: &str,
    new_markdown: &str,
    opts: &ConvertOptions,
) -> ConvertResult<Vec<Loss>> {
    // From the patch itself: what a regenerated stretch's base had that the
    // stretch, as it will be sent, has not.
    let (body, regenerated) =
        patch_recording(base_storage, base_map, base_markdown, new_markdown, opts)?;
    let mut out = Vec::new();
    for stretch in regenerated {
        let Some(first) = base_map.blocks.get(stretch.old_index) else {
            continue;
        };
        let last = &base_map.blocks[stretch.old_index + stretch.old_len - 1];
        let base =
            &base_storage[first.storage_span.0..last.storage_span.1.max(first.storage_span.0)];
        let kept = lossy_in(&body[stretch.span.0..stretch.span.1]);
        let what: Vec<String> = lossy_in(base)
            .into_iter()
            .filter(|loss| !kept.contains(loss))
            .collect();
        if !what.is_empty() {
            out.push(Loss {
                line: stretch.line,
                what,
            });
        }
    }
    Ok(out)
}

/// What in a piece of storage the Markdown cannot carry back (see the
/// lossiness table in `docs/format.md`).
fn lossy_in(raw: &str) -> Vec<String> {
    fn walk(nodes: &[dom::Node], out: &mut Vec<String>) {
        for node in nodes {
            let Some(el) = node.as_element() else {
                continue;
            };
            let name = el.local();
            let styled = el.attr("style").is_some() || el.attr("class").is_some();
            let loss = match name {
                "span" | "font" if styled || name == "font" => {
                    Some("text colour or font".to_string())
                }
                "colgroup" | "col" => Some("column widths".to_string()),
                "td" | "th" if el.attr("data-highlight-colour").is_some() => {
                    Some("cell colour".to_string())
                }
                "td" | "th" if crate::to_markdown::is_numbering_cell(el) => {
                    Some("row numbers".to_string())
                }
                "a" if el.attr("data-card-appearance").is_some() => Some("smart link".to_string()),
                "a" if el.attr("title").is_some() => Some("link title".to_string()),
                "emoticon" if el.attr_local("emoji-id").is_some() => Some("emoji".to_string()),
                "task-id" => Some("task id".to_string()),
                "table" if !el.attrs.is_empty() => Some("table layout or width".to_string()),
                "p" | "td" | "th" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li"
                | "ul" | "ol"
                    if el.attr("style").is_some() =>
                {
                    Some(format!("styling on <{name}>"))
                }
                _ => None,
            };
            if let Some(loss) = loss {
                if !out.contains(&loss) {
                    out.push(loss);
                }
            }
            walk(&el.children, out);
        }
    }
    let mut out = Vec::new();
    if let Ok(nodes) = dom::parse_fragment(raw) {
        walk(&nodes, &mut out);
    }
    if raw.contains("&nbsp;") || raw.contains('\u{a0}') {
        out.push("non-breaking spaces".to_string());
    }
    out
}

/// The rows of a table, or the items of a list or task list, as one block
/// holds them: in its Markdown, each unit's text; in its storage, each unit's
/// byte span and the container's tag.
struct Units {
    texts: Vec<String>,
}

/// The top-level units of a table or list block's Markdown: its rows (the
/// delimiter row is not one) or its items, each with its lines.
fn md_units(markdown: &str) -> Option<(String, Units)> {
    use comrak::nodes::NodeValue;
    let arena = comrak::Arena::new();
    let root = mdblock::parse(&arena, markdown);
    let mut blocks = root.children();
    let block = blocks.next()?;
    if blocks.next().is_some() {
        return None;
    }
    let kind = match &block.data.borrow().value {
        NodeValue::Table(_) => "table".to_string(),
        NodeValue::List(l) => format!("list:{:?}:{}", l.list_type, l.start),
        _ => return None,
    };
    let lines: Vec<&str> = markdown.lines().collect();
    let texts = block
        .children()
        .map(|unit| {
            let pos = unit.data.borrow().sourcepos;
            let (start, end) = (
                pos.start.line.saturating_sub(1),
                pos.end.line.min(lines.len()),
            );
            hash_text(
                &lines
                    .get(start..end)
                    .map(|l| l.join("\n"))
                    .unwrap_or_default(),
            )
        })
        .collect();
    Some((kind, Units { texts }))
}

/// The byte spans of a table's `<tr>`s, or a list's `<li>`s, or a task
/// list's `<ac:task>`s, in `storage` — with the name of the element holding
/// them, so two blocks can be told to be of one kind.
fn storage_units(storage: &str) -> Option<(String, Vec<(usize, usize)>)> {
    let nodes = dom::parse_fragment(storage).ok()?;
    let mut elements = nodes.iter().filter(|n| !n.is_blank());
    let top = elements.next()?.as_element()?;
    if elements.next().is_some() {
        return None;
    }
    let (container, unit) = match top.local() {
        "table" => {
            let body = top
                .child_elements()
                .find(|c| c.local() == "tbody")
                .unwrap_or(top);
            (body, "tr")
        }
        "ul" | "ol" => (top, "li"),
        "task-list" => (top, "task"),
        _ => return None,
    };
    let mut spans = Vec::new();
    for child in &container.children {
        match child.as_element() {
            Some(el) if el.local() == unit => spans.push(el.span),
            Some(_) => return None,
            None if child.is_blank() => {}
            None => return None,
        }
    }
    Some((top.name.clone(), spans))
}

/// [`patch`] inside one table, list or task list: the base's own bytes for
/// every unit whose Markdown is unchanged, the generated ones for the rest,
/// inside the base's container — its attributes, `<colgroup>` and all. `None`
/// whenever the block cannot be matched unit for unit; the caller then
/// regenerates it whole, as before.
fn patch_inside(
    kind: BlockKind,
    base_raw: &str,
    base_md: &str,
    new_md: &str,
    line_offset: usize,
    opts: &ConvertOptions,
) -> Option<String> {
    if !matches!(
        kind,
        BlockKind::Table | BlockKind::List | BlockKind::TaskList
    ) {
        return None;
    }
    let (base_kind, base_units) = md_units(base_md)?;
    let (new_kind, new_units) = md_units(new_md)?;
    if base_kind != new_kind {
        return None;
    }
    let (base_tag, base_spans) = storage_units(base_raw)?;
    let generated = generate_at(new_md, opts, line_offset, 0).ok()?;
    let (new_tag, new_spans) = storage_units(&generated)?;
    if base_tag != new_tag
        || base_spans.len() != base_units.texts.len()
        || new_spans.len() != new_units.texts.len()
        || base_spans.is_empty()
    {
        return None;
    }
    let base_rows: Vec<&str> = base_spans.iter().map(|(s, e)| &base_raw[*s..*e]).collect();
    let numbering = (kind == BlockKind::Table)
        .then(|| row_numbering(&base_rows))
        .flatten();
    let mut out = String::with_capacity(base_raw.len());
    out.push_str(&base_raw[..base_spans[0].0]);
    for op in capture_diff_slices(Algorithm::RawMyers, &base_units.texts, &new_units.texts) {
        match op {
            DiffOp::Equal { old_index, len, .. } => {
                for (start, end) in &base_spans[old_index..old_index + len] {
                    out.push_str(&base_raw[*start..*end]);
                }
            }
            DiffOp::Delete { .. } => {}
            DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            }
            | DiffOp::Replace {
                old_index,
                new_index,
                new_len,
                ..
            } => {
                let old_len = match op {
                    DiffOp::Replace { old_len, .. } => old_len,
                    _ => 0,
                };
                for (j, (start, end)) in
                    new_spans[new_index..new_index + new_len].iter().enumerate()
                {
                    let unit = &generated[*start..*end];
                    if kind == BlockKind::TaskList {
                        // A ticked or edited task keeps its id (and uuid):
                        // Cloud does not give a task without one a new id.
                        match base_rows.get(old_index + j).filter(|_| j < old_len) {
                            Some(base_task) => out.push_str(&task_like(unit, base_task)),
                            None => out.push_str(unit),
                        }
                        continue;
                    }
                    if kind != BlockKind::Table {
                        out.push_str(unit);
                        continue;
                    }
                    // A replaced row is shaped like the row it replaces; an
                    // added one like a body row of the base.
                    let (base_row, own) = if j < old_len {
                        (base_rows[old_index + j], true)
                    } else {
                        (base_rows[old_index.max(1).min(base_rows.len() - 1)], false)
                    };
                    let number = numbering.map(|offset| (new_index + j) as i64 + offset);
                    out.push_str(&row_like(unit, base_row, own, number));
                }
            }
        }
    }
    out.push_str(&base_raw[base_spans[base_spans.len() - 1].1..]);
    dom::check_well_formed(&out).ok()?;
    Some(out)
}

/// A regenerated `<ac:task>` with its base task's `ac:task-id` and
/// `ac:task-uuid`, which the generator does not write.
fn task_like(generated: &str, base_task: &str) -> String {
    let element = |raw: &str, name: &str| -> Option<String> {
        let open = format!("<ac:{name}>");
        let close = format!("</ac:{name}>");
        let start = raw.find(&open)?;
        let end = raw[start..].find(&close)? + start + close.len();
        Some(raw[start..end].to_string())
    };
    let Some(after_open) = generated.strip_prefix("<ac:task>") else {
        return generated.to_string();
    };
    let mut ids = String::new();
    for name in ["task-id", "task-uuid"] {
        if element(generated, name).is_none() {
            if let Some(kept) = element(base_task, name) {
                ids.push_str(&kept);
            }
        }
    }
    format!("<ac:task>{ids}{after_open}")
}

/// For a table with numbered rows, what to add to a row's index to get its
/// number: the first numbered row's number less its index. `None` for a table
/// without them.
fn row_numbering(rows: &[&str]) -> Option<i64> {
    rows.iter().enumerate().find_map(|(index, row)| {
        let cells = row_cells(row)?;
        let first = cells.first()?;
        let number = first
            .numbering
            .then(|| first.text.trim().parse::<i64>().ok())
            .flatten()?;
        Some(number - index as i64)
    })
}

/// One cell of a table row, as [`row_like`] needs it.
struct RowCell {
    span: (usize, usize),
    /// `td` or `th`.
    tag: String,
    numbering: bool,
    text: String,
}

fn row_cells(row: &str) -> Option<Vec<RowCell>> {
    let nodes = dom::parse_fragment(row).ok()?;
    let tr = nodes
        .iter()
        .find_map(|n| n.as_element())
        .filter(|e| e.local() == "tr")?;
    Some(
        tr.child_elements()
            .filter(|c| matches!(c.local(), "td" | "th"))
            .map(|c| RowCell {
                span: c.span,
                tag: c.local().to_string(),
                numbering: crate::to_markdown::is_numbering_cell(c),
                text: c.text(),
            })
            .collect(),
    )
}

/// A regenerated table row made to fit its table: each cell keeps the kind
/// (`td` or `th`) its base row's cell has — Markdown's header row would
/// otherwise turn the first row into headers, and a row header into data —
/// and in a table with numbered rows the row starts with its number cell:
/// the base row's own when `own`, else a new one numbered `number`.
fn row_like(generated: &str, base_row: &str, own: bool, number: Option<i64>) -> String {
    let (Some(cells), Some(base)) = (row_cells(generated), row_cells(base_row)) else {
        return generated.to_string();
    };
    let base_numbering = base.first().filter(|c| c.numbering);
    let kinds: Vec<&str> = base
        .iter()
        .filter(|c| !c.numbering)
        .map(|c| c.tag.as_str())
        .collect();
    let Some(first) = cells.first() else {
        return generated.to_string();
    };
    let mut out = String::with_capacity(generated.len() + 48);
    out.push_str(&generated[..first.span.0]);
    match (base_numbering, number) {
        (Some(cell), _) if own => out.push_str(&base_row[cell.span.0..cell.span.1]),
        (Some(cell), Some(n)) => out.push_str(&format!(
            r#"<{tag} class="numberingColumn">{n}</{tag}>"#,
            tag = if cell.tag == "th" && n > 0 {
                "td"
            } else {
                cell.tag.as_str()
            }
        )),
        _ => {}
    }
    let mut cursor = first.span.0;
    for (i, cell) in cells.iter().enumerate() {
        out.push_str(&generated[cursor..cell.span.0]);
        let raw = &generated[cell.span.0..cell.span.1];
        let want = kinds
            .get(i)
            .or(kinds.last())
            .copied()
            .unwrap_or(cell.tag.as_str());
        if want == cell.tag {
            out.push_str(raw);
        } else {
            let open = format!("<{}", cell.tag);
            let close = format!("</{}>", cell.tag);
            let mut retagged = format!("<{want}{}", &raw[open.len()..]);
            if retagged.ends_with(&close) {
                retagged.truncate(retagged.len() - close.len());
                retagged.push_str(&format!("</{want}>"));
            }
            out.push_str(&retagged);
        }
        cursor = cell.span.1;
    }
    out.push_str(&generated[cursor..]);
    out
}

/// A character XML 1.0 does not allow anywhere in a document.
fn forbidden_in_xml(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{8}' | '\u{B}' | '\u{C}' | '\u{E}'..='\u{1F}' | '\u{FFFE}' | '\u{FFFF}')
}

fn self_generate(
    new_texts: &[String],
    new_ranges: &[(usize, usize)],
    start: usize,
    len: usize,
    opts: &ConvertOptions,
    out: &mut String,
) -> ConvertResult<()> {
    for i in start..start + len {
        let text = &new_texts[i];
        if text.trim().is_empty() {
            continue;
        }
        out.push_str(&generate_at(text, opts, new_ranges[i].0, 0)?);
        out.push('\n');
    }
    Ok(())
}

/// Put back on a regenerated panel the `containerLevel` parameter its base
/// had: the Cloud editor puts it on every panel, Markdown has no spelling for
/// it, and the panel is shown as an alert without it.
fn restore_container_level(base: &str, generated: &str) -> String {
    const OPEN: &str = r#"<ac:parameter ac:name="containerLevel">"#;
    if !base.contains(OPEN) || generated.contains(OPEN) {
        return generated.to_string();
    }
    let trimmed = base.trim_start();
    if !trimmed.starts_with("<ac:structured-macro") {
        return generated.to_string();
    }
    let Some(start) = base.find(OPEN) else {
        return generated.to_string();
    };
    let Some(len) = base[start..].find("</ac:parameter>") else {
        return generated.to_string();
    };
    let param = &base[start..start + len + "</ac:parameter>".len()];
    let lead = generated.len() - generated.trim_start().len();
    let body = &generated[lead..];
    if !body.starts_with("<ac:structured-macro") {
        return generated.to_string();
    }
    let Some(open_end) = body.find('>') else {
        return generated.to_string();
    };
    format!(
        "{}{}{param}{}",
        &generated[..lead],
        &body[..=open_end],
        &body[open_end + 1..]
    )
}

/// Put back into a regenerated block the smart-link look its base's links
/// had: Markdown has no spelling for `data-card-appearance` (an inline card,
/// a block card, an embed), so a regenerated `<a href="X">` takes the
/// appearance the base gave a link to X — in order, once each. A link whose
/// address changed is a new, plain link.
fn restore_cards(base: &str, generated: &str) -> String {
    if !base.contains("data-card-appearance") {
        return generated.to_string();
    }
    let Ok(nodes) = dom::parse_fragment(base) else {
        return generated.to_string();
    };
    fn collect(nodes: &[dom::Node], found: &mut Vec<(String, String)>) {
        for node in nodes {
            let dom::Node::Element(el) = node else {
                continue;
            };
            if el.name == "a" {
                if let (Some(href), Some(card)) = (el.attr("href"), el.attr("data-card-appearance"))
                {
                    found.push((dom::unescape(href), card.to_string()));
                }
            }
            collect(&el.children, found);
        }
    }
    let mut found = Vec::new();
    collect(&nodes, &mut found);
    let mut used = vec![false; found.len()];
    let mut out = String::with_capacity(generated.len() + found.len() * 32);
    let mut rest = generated;
    while let Some(at) = rest.find("<a href=\"") {
        out.push_str(&rest[..at]);
        let tag_end = rest[at..].find('>').map_or(rest.len(), |e| at + e);
        let tag = &rest[at..tag_end];
        let href = tag
            .strip_prefix("<a href=\"")
            .and_then(|t| t.strip_suffix('"'))
            .map(dom::unescape);
        let card = href.and_then(|href| {
            let i = (0..found.len()).find(|&i| !used[i] && found[i].0 == href)?;
            used[i] = true;
            Some(found[i].1.clone())
        });
        out.push_str(tag);
        if let Some(card) = card {
            out.push_str(&format!(
                r#" data-card-appearance="{}""#,
                dom::escape_attr(&card)
            ));
        }
        rest = &rest[tag_end..];
    }
    out.push_str(rest);
    out
}

/// Put back into a regenerated block the `ac:emoticon` elements its base had.
///
/// Markdown shows an emoticon as its character, and the generator writes a
/// character back as text — which for a Cloud emoji is not what the editor
/// stores (`ac:emoji-id`, `ac:emoji-shortname`), and for a legacy one is no
/// emoticon at all. Each character the base showed for an emoticon is turned
/// back into that element where it occurs in the new text, in order and once
/// each; an emoji typed in stays a character, and one deleted is gone. Text
/// in tags, CDATA and code is left alone.
fn restore_emoticons(base: &str, generated: &str) -> String {
    if !base.contains("emoticon") {
        return generated.to_string();
    }
    let Ok(nodes) = dom::parse_fragment(base) else {
        return generated.to_string();
    };
    fn collect(nodes: &[dom::Node], base: &str, found: &mut Vec<(String, String)>) {
        for node in nodes {
            let dom::Node::Element(el) = node else {
                continue;
            };
            if el.local() == "emoticon" && el.name.starts_with("ac:") {
                if let Some(text) = macros::emoticon_text(el) {
                    found.push((text, base[el.span.0..el.span.1].to_string()));
                }
            }
            collect(&el.children, base, found);
        }
    }
    let mut found = Vec::new();
    collect(&nodes, base, &mut found);
    if found.is_empty() {
        return generated.to_string();
    }
    let mut used = vec![false; found.len()];
    let mut out = String::with_capacity(generated.len() + found.len() * 64);
    let mut code = 0usize;
    let mut rest = generated;
    while let Some(ch) = rest.chars().next() {
        if rest.starts_with("<![CDATA[") {
            let end = rest.find("]]>").map_or(rest.len(), |e| e + 3);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        if ch == '<' {
            let end = rest.find('>').map_or(rest.len(), |e| e + 1);
            let tag = &rest[..end];
            let name: String = tag
                .trim_start_matches(['<', '/'])
                .chars()
                .take_while(|c| c.is_alphanumeric())
                .collect();
            if matches!(name.as_str(), "code" | "pre") && !tag.ends_with("/>") {
                if tag.starts_with("</") {
                    code = code.saturating_sub(1);
                } else {
                    code += 1;
                }
            }
            out.push_str(tag);
            rest = &rest[end..];
            continue;
        }
        let hit = (code == 0)
            .then(|| (0..found.len()).find(|&i| !used[i] && rest.starts_with(found[i].0.as_str())))
            .flatten();
        match hit {
            Some(i) => {
                used[i] = true;
                out.push_str(&found[i].1);
                rest = &rest[found[i].0.len()..];
            }
            None => {
                out.push(ch);
                rest = &rest[ch.len_utf8()..];
            }
        }
    }
    out
}

/// The gap after a block when it holds markup — the tags of a layout between
/// two of its blocks, or around the last — which must stay when the block is
/// deleted or regenerated. Whitespace alone is not kept.
fn structural_gap<'s>(storage: &'s str, map: &BlockMap, index: usize) -> &'s str {
    let (_, end) = map.blocks[index].storage_span;
    let gap_end = map
        .blocks
        .get(index + 1)
        .map(|b| b.storage_span.0)
        .unwrap_or(storage.len());
    let gap = &storage[end..gap_end.max(end)];
    if gap.contains('<') {
        gap
    } else {
        ""
    }
}

/// A block's original bytes *plus* the whitespace that followed it, so copying
/// a run of unchanged blocks reproduces the base byte-for-byte.
fn verbatim_with_gap<'s>(storage: &'s str, map: &BlockMap, index: usize) -> &'s str {
    let (start, end) = map.blocks[index].storage_span;
    let gap_end = map
        .blocks
        .get(index + 1)
        .map(|b| b.storage_span.0)
        .unwrap_or(storage.len());
    &storage[start..gap_end.max(end)]
}

/// Refuse to patch against a block map that no longer describes the base.
///
/// Getting this wrong is the one failure mode that silently corrupts a page, so
/// the check is deliberately strict: any disagreement sends the caller to a full
/// regeneration instead.
fn check_map_matches(
    base_storage: &str,
    base_map: &BlockMap,
    base_markdown: &str,
) -> ConvertResult<()> {
    base_map
        .validate_spans(base_storage)
        .map_err(|e| ConvertError::StaleBlockMap(e.to_string()))?;
    base_map
        .validate_md_spans()
        .map_err(|e| ConvertError::StaleBlockMap(e.to_string()))?;

    let ranges = mdblock::split_blocks(base_markdown);
    if ranges.len() != base_map.blocks.len() {
        return Err(ConvertError::StaleBlockMap(format!(
            "base Markdown splits into {} blocks but the map has {}",
            ranges.len(),
            base_map.blocks.len()
        )));
    }
    for (i, (range, entry)) in ranges.iter().zip(&base_map.blocks).enumerate() {
        if *range != entry.md_span {
            return Err(ConvertError::StaleBlockMap(format!(
                "block {i}: base Markdown occupies lines {:?} but the map says {:?}",
                range, entry.md_span
            )));
        }
        let text = slice_lines(base_markdown, range.0, range.1);
        if hash_text(&text) != entry.hash
            && crate::blockmap::hash_text_unpadded_legacy(&text) != entry.hash
        {
            return Err(ConvertError::StaleBlockMap(format!(
                "block {i}: base Markdown does not match the recorded hash"
            )));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Close a marker — or, when it was opened and nothing came between, take
/// the empty pair back out.
fn emit_marker_close(out: &mut String, r: &str) {
    let open = marker_open(r);
    if out.ends_with(&open) {
        out.truncate(out.len() - open.len());
    } else {
        out.push_str(MARKER_CLOSE);
    }
}

/// The first HTML comment in `s`, delimiters included.
fn first_comment(s: &str) -> &str {
    let s = s.trim_start();
    match s.find("-->") {
        Some(end) => &s[..end + 3],
        None => s,
    }
}

/// CDATA cannot contain `]]>`; split the section around every occurrence.
fn cdata(body: &str) -> String {
    format!("<![CDATA[{}]]>", body.replace("]]>", "]]]]><![CDATA[>"))
}

fn cdata_text(label: &str) -> String {
    cdata(&strip_tags(label))
}

/// Inline markup has no place in a CDATA link body or an `alt` attribute.
fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    for c in s.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    dom::unescape(&out)
}

/// Undo `to_markdown`'s angle-bracket wrapping of destinations with spaces.
/// `url` with its percent-escapes decoded, when it has any that decode to
/// UTF-8 text.
fn percent_decoded(url: &str) -> Option<String> {
    if !url.contains('%') {
        return None;
    }
    let decoded = percent_encoding::percent_decode_str(url)
        .decode_utf8()
        .ok()?;
    (decoded != url).then(|| decoded.into_owned())
}

fn unwrap_destination(url: &str) -> String {
    url.strip_prefix('<')
        .and_then(|u| u.strip_suffix('>'))
        .unwrap_or(url)
        .to_string()
}

/// The title and body of a `<details><summary>…</summary>…</details>` block.
fn split_details(literal: &str) -> Option<(String, String)> {
    let l = literal.trim();
    if !l.starts_with("<details") {
        return None;
    }
    let open = l.find("<summary")?;
    let title_start = l[open..].find('>')? + open + 1;
    let title_end = l[title_start..].find("</summary>")? + title_start;
    let body_start = title_end + "</summary>".len();
    let body_end = l.rfind("</details>").unwrap_or(l.len());
    if body_end < body_start {
        return None;
    }
    Some((
        l[title_start..title_end].to_string(),
        l[body_start..body_end].to_string(),
    ))
}

/// A first child that is a paragraph consisting solely of bold text.
/// How deep a Markdown node's subtree goes, counted without recursion.
fn depth_of<'a>(node: &'a AstNode<'a>) -> usize {
    let mut deepest = 0;
    let mut pending = vec![(node, 1usize)];
    while let Some((next, depth)) = pending.pop() {
        deepest = deepest.max(depth);
        pending.extend(next.children().map(|c| (c, depth + 1)));
    }
    deepest
}

/// One piece of inline HTML, as CommonMark split it out of the text.
#[derive(Debug, PartialEq)]
enum HtmlTag {
    Open(String),
    Close(String),
    /// `<x/>`, a comment, a declaration: complete in itself.
    Whole,
}

fn html_tag(html: &str) -> HtmlTag {
    let name_of = |rest: &str| -> String {
        rest.chars()
            .take_while(|c| c.is_alphanumeric() || matches!(c, ':' | '-' | '_'))
            .collect()
    };
    if let Some(rest) = html.strip_prefix("</") {
        return HtmlTag::Close(name_of(rest));
    }
    match html.strip_prefix('<') {
        Some(rest) if !rest.starts_with(['!', '?']) && !html.ends_with("/>") => {
            HtmlTag::Open(name_of(rest))
        }
        _ => HtmlTag::Whole,
    }
}

/// Which of these siblings are inline HTML tags that open or close nothing
/// among them. Prose like `Vec<T>` or `a <b` reads to CommonMark as a tag;
/// sent up as one, it is an element that never closes and the whole body is
/// refused. Those go up as the text they were written as. Balanced tags —
/// `<u>…</u>`, `<sub>…</sub>` — and void ones pass through as markup.
fn unbalanced_html<'a>(children: &[&'a AstNode<'a>]) -> Vec<bool> {
    let mut as_text = vec![false; children.len()];
    let mut open: Vec<(usize, String)> = Vec::new();
    for (i, child) in children.iter().enumerate() {
        let NodeValue::HtmlInline(h) = &child.data.borrow().value else {
            continue;
        };
        if marks::parse_marker(h.trim()).is_some() {
            continue;
        }
        match html_tag(h) {
            HtmlTag::Open(name) if dom::is_void(&name) => {}
            HtmlTag::Open(name) => open.push((i, name)),
            HtmlTag::Close(name) if dom::is_void(&name) => {}
            HtmlTag::Close(name) => match open.iter().rposition(|(_, n)| *n == name) {
                Some(at) => {
                    // Whatever opened inside it and never closed is text.
                    for (j, _) in open.drain(at..).skip(1) {
                        as_text[j] = true;
                    }
                }
                None => as_text[i] = true,
            },
            HtmlTag::Whole => {}
        }
    }
    for (j, _) in open {
        as_text[j] = true;
    }
    as_text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gen(md: &str) -> String {
        generate(
            md,
            &ConvertOptions {
                attachment_dir: ".page".into(),
                ..Default::default()
            },
        )
        .unwrap()
    }

    /// A page of nothing but spacer paragraphs has no blocks: all of it is
    /// gap, kept by a push whether or not something is added after it.
    #[test]
    fn a_body_with_no_blocks_is_kept_by_a_patch() {
        let opts = ConvertOptions::default();
        let storage = "<p></p><p> </p>";
        let c = crate::storage_to_markdown(storage, &opts).unwrap();
        assert!(c.block_map.is_empty());
        assert_eq!(
            patch(storage, &c.block_map, &c.markdown, &c.markdown, &opts).unwrap(),
            storage
        );
        let added = patch(storage, &c.block_map, &c.markdown, "Фраза 1.\n", &opts).unwrap();
        assert!(added.starts_with(storage), "{added}");
        assert!(added.contains("Фраза 1."), "{added}");
    }

    /// A line CommonMark takes for an HTML block but that is no markup — a
    /// stray closing tag alone on a line — is read as the Markdown it is:
    /// the tag as text, and what follows it still converted.
    #[test]
    fn a_line_that_only_looked_like_html_is_read_as_markdown() {
        assert_eq!(
            gen("</u>\n[link](https://example.com)\n"),
            "<p>&lt;/u&gt; <a href=\"https://example.com\">link</a></p>"
        );
        assert_eq!(gen("- </u>\n"), "<ul><li>&lt;/u&gt;</li></ul>");
    }

    /// A page whose title is a number is linked by that title, not taken for
    /// the page with that id: which the target is, is said, not guessed.
    #[test]
    fn a_page_titled_with_a_number_is_linked_by_title() {
        let mut opts = ConvertOptions::default();
        opts.link_targets
            .insert("2024.md".into(), crate::PageTarget::Title("2024".into()));
        opts.link_targets
            .insert("Plan.md".into(), crate::PageTarget::Id("1001".into()));
        let out = generate("[year](2024.md) and [plan](Plan.md)\n", &opts).unwrap();
        assert!(out.contains(r#"ri:content-title="2024""#), "{out}");
        assert!(!out.contains(r#"ri:content-id="2024""#), "{out}");
        assert!(out.contains(r#"ri:content-id="1001""#), "{out}");
    }

    #[test]
    fn paragraphs_and_headings() {
        assert_eq!(gen("hello\n"), "<p>hello</p>");
        assert_eq!(gen("## Title\n"), "<h2>Title</h2>");
    }

    #[test]
    fn inline_emphasis() {
        assert_eq!(
            gen("**a** *b* ~~c~~ `d`\n"),
            "<p><strong>a</strong> <em>b</em> <del>c</del> <code>d</code></p>"
        );
    }

    #[test]
    fn inline_html_survives() {
        assert_eq!(gen("x<sub>1</sub>\n"), "<p>x<sub>1</sub></p>");
    }

    /// Prose that CommonMark reads as a tag must not reach storage as one: an
    /// element that never closes makes Confluence refuse the whole body.
    #[test]
    fn unclosed_inline_html_goes_up_as_text() {
        assert_eq!(gen("Use Vec<T> here.\n"), "<p>Use Vec&lt;T&gt; here.</p>");
        assert_eq!(gen("a <b>bold\n"), "<p>a &lt;b&gt;bold</p>");
        assert_eq!(gen("stray </u> close\n"), "<p>stray &lt;/u&gt; close</p>");
        assert_eq!(
            gen("**Map<K, V>**\n"),
            "<p><strong>Map&lt;K, V&gt;</strong></p>"
        );
        // Inside a balanced pair, only the unbalanced tag is text.
        assert_eq!(gen("<u>Vec<T></u>\n"), "<p><u>Vec&lt;T&gt;</u></p>");
        // Balanced and void tags are still markup.
        assert_eq!(
            gen("H<sub>2</sub>O and x<sup>2</sup>\n"),
            "<p>H<sub>2</sub>O and x<sup>2</sup></p>"
        );
        assert_eq!(gen("one<br>two\n"), "<p>one<br />two</p>");
        assert_eq!(gen("one<br/>two\n"), "<p>one<br/>two</p>");
    }

    #[test]
    fn text_is_escaped() {
        assert_eq!(gen("a < b & c > d\n"), "<p>a &lt; b &amp; c &gt; d</p>");
    }

    #[test]
    fn lists() {
        assert_eq!(gen("- a\n- b\n"), "<ul><li>a</li><li>b</li></ul>");
        assert_eq!(gen("1. a\n2. b\n"), "<ol><li>a</li><li>b</li></ol>");
        assert_eq!(
            gen("- a\n  - b\n"),
            "<ul><li>a<ul><li>b</li></ul></li></ul>"
        );
    }

    #[test]
    fn task_lists() {
        assert_eq!(
            gen("- [x] done\n- [ ] todo\n"),
            concat!(
                "<ac:task-list>",
                "<ac:task><ac:task-status>complete</ac:task-status><ac:task-body>done</ac:task-body></ac:task>",
                "<ac:task><ac:task-status>incomplete</ac:task-status><ac:task-body>todo</ac:task-body></ac:task>",
                "</ac:task-list>"
            )
        );
    }

    #[test]
    fn code_fence_becomes_the_code_macro() {
        assert_eq!(
            gen("```rust\nfn a() {}\n```\n"),
            concat!(
                r#"<ac:structured-macro ac:name="code" ac:schema-version="1">"#,
                r#"<ac:parameter ac:name="language">rust</ac:parameter>"#,
                "<ac:plain-text-body><![CDATA[fn a() {}]]></ac:plain-text-body>",
                "</ac:structured-macro>"
            )
        );
    }

    #[test]
    fn cdata_end_marker_inside_code_is_split() {
        let out = gen("```\na]]>b\n```\n");
        assert!(out.contains("<![CDATA[a]]]]><![CDATA[>b]]>"), "{out}");
        // And the result is still parseable back to the original text.
        let doc = dom::parse_fragment(&out).unwrap();
        let el = doc[0].as_element().unwrap();
        assert_eq!(macros::plain_text_body(el).as_deref(), Some("a]]>b"));
    }

    #[test]
    fn alerts_become_admonitions() {
        assert_eq!(
            gen("> [!WARNING] Careful\n> Do not.\n"),
            concat!(
                r#"<ac:structured-macro ac:name="warning" ac:schema-version="1">"#,
                r#"<ac:parameter ac:name="title">Careful</ac:parameter>"#,
                "<ac:rich-text-body><p>Do not.</p></ac:rich-text-body>",
                "</ac:structured-macro>"
            )
        );
    }

    #[test]
    fn an_escaped_checkbox_is_text_not_a_task() {
        let out = gen("- \\[x\\] is not a checkbox here\n- another\n");
        assert_eq!(
            out,
            "<ul><li>[x] is not a checkbox here</li><li>another</li></ul>"
        );
        let out = gen("- [x] done\n- [ ] open\n");
        assert!(out.starts_with("<ac:task-list>"), "{out}");
    }

    #[test]
    fn a_body_that_is_one_bold_paragraph_stays_the_body() {
        let out = gen("> [!NOTE]\n> **Whole bold body**\n");
        assert!(!out.contains("ac:name=\"title\""), "{out}");
        assert!(
            out.contains("<p><strong>Whole bold body</strong></p>"),
            "{out}"
        );
    }

    #[test]
    fn a_body_that_merely_starts_bold_is_not_stolen_as_a_title() {
        let out = gen("> [!NOTE]\n> **Bold** start of a sentence.\n");
        assert!(!out.contains("ac:name=\"title\""), "{out}");
        assert!(out.contains("<strong>Bold</strong>"), "{out}");
    }

    #[test]
    fn plain_blockquotes_stay_blockquotes() {
        assert_eq!(gen("> quoted\n"), "<blockquote><p>quoted</p></blockquote>");
    }

    #[test]
    fn tables() {
        assert_eq!(
            gen("| a | b |\n| --- | --- |\n| 1 | 2 |\n"),
            concat!(
                "<table><tbody>",
                "<tr><th><p>a</p></th><th><p>b</p></th></tr>",
                "<tr><td><p>1</p></td><td><p>2</p></td></tr>",
                "</tbody></table>"
            )
        );
    }

    #[test]
    fn attachment_images_and_external_images() {
        assert_eq!(
            gen("![Chart](.page/chart.png)\n"),
            r#"<p><ac:image ac:alt="Chart"><ri:attachment ri:filename="chart.png" /></ac:image></p>"#
        );
        assert_eq!(
            gen("![](https://x.test/a.png)\n"),
            r#"<p><ac:image><ri:url ri:value="https://x.test/a.png" /></ac:image></p>"#
        );
    }

    #[test]
    fn links() {
        assert_eq!(
            gen("[docs](https://x.test/a)\n"),
            r#"<p><a href="https://x.test/a">docs</a></p>"#
        );
        let mut opts = ConvertOptions::default();
        opts.link_targets.insert(
            "runbook.md".into(),
            crate::PageTarget::Title("Runbook".into()),
        );
        assert_eq!(
            generate("[the runbook](runbook.md)\n", &opts).unwrap(),
            r#"<p><ac:link><ri:page ri:content-title="Runbook" /><ac:plain-text-link-body><![CDATA[the runbook]]></ac:plain-text-link-body></ac:link></p>"#
        );
    }

    #[test]
    fn details_written_the_github_way_is_one_expand() {
        let out = gen("<details><summary>More</summary>\n\npara one\n\n</details>\n");
        assert_eq!(
            out,
            concat!(
                r#"<ac:structured-macro ac:name="expand" ac:schema-version="1">"#,
                r#"<ac:parameter ac:name="title">More</ac:parameter>"#,
                "<ac:rich-text-body><p>para one</p></ac:rich-text-body></ac:structured-macro>"
            )
        );
    }

    #[test]
    fn expand_round_trips_through_details() {
        assert_eq!(
            gen("<details><summary>More</summary>\nhidden\n</details>\n"),
            concat!(
                r#"<ac:structured-macro ac:name="expand" ac:schema-version="1">"#,
                r#"<ac:parameter ac:name="title">More</ac:parameter>"#,
                "<ac:rich-text-body><p>hidden</p></ac:rich-text-body>",
                "</ac:structured-macro>"
            )
        );
    }

    #[test]
    fn toc_marker_round_trips() {
        assert_eq!(
            gen("<!-- confed:toc -->\n"),
            r#"<ac:structured-macro ac:name="toc" ac:schema-version="1" />"#
        );
    }

    #[test]
    fn preserved_fence_is_emitted_verbatim() {
        let raw = r#"<ac:structured-macro ac:name="jira" ac:macro-id="7f1a"><ac:parameter ac:name="key">PROJ-142</ac:parameter></ac:structured-macro>"#;
        assert_eq!(gen(&format!("```confluence\n{raw}\n```\n")), raw);
    }

    #[test]
    fn a_corrupted_preserved_fence_is_refused_with_its_line() {
        let md = "intro\n\n```confluence\n<ac:structured-macro ac:name=\"jira\">\n```\n";
        let err = generate(md, &ConvertOptions::default()).unwrap_err();
        match err {
            ConvertError::InvalidPreservedBlock { line, .. } => assert_eq!(line, 3),
            other => panic!("expected InvalidPreservedBlock, got {other:?}"),
        }
    }

    #[test]
    fn hard_breaks_become_br() {
        assert_eq!(gen("a\\\nb\n"), "<p>a<br />b</p>");
    }

    #[test]
    fn thematic_break() {
        assert_eq!(gen("---\n"), "<hr />");
    }
}

/// A page link by title, as Data Center stores them: the space key only for
/// another space, the link text only when it is not just the title.
fn page_link_by_title(title: &str, space: Option<&str>, label: &str) -> String {
    let space = space
        .map(|s| format!(r#" ri:space-key="{}""#, dom::escape_attr(s)))
        .unwrap_or_default();
    let body = if label == dom::escape_text(title) || label.trim().is_empty() {
        String::new()
    } else {
        link_body(label)
    };
    format!(
        r#"<ac:link><ri:page{space} ri:content-title="{}" />{body}</ac:link>"#,
        dom::escape_attr(title)
    )
}

/// The body of an `ac:link`: rich when the label carries inline markup, which
/// CDATA would flatten, plain otherwise.
fn link_body(label: &str) -> String {
    if label.contains('<') {
        format!("<ac:link-body>{label}</ac:link-body>")
    } else {
        format!(
            "<ac:plain-text-link-body>{}</ac:plain-text-link-body>",
            cdata_text(label)
        )
    }
}

/// `(space key, title)` of a `<base>/display/KEY/Title` page URL.
fn display_url(base: &str, url: &str) -> Option<(String, String)> {
    let base = base.trim_end_matches('/');
    if base.is_empty() {
        return None;
    }
    let rest = url.strip_prefix(base)?.strip_prefix("/display/")?;
    let (space, title) = rest.split_once('/')?;
    if space.is_empty() || title.is_empty() || space.starts_with('~') || title.contains('/') {
        return None;
    }
    let title = title.split(['?', '#']).next()?.replace('+', " ");
    let title = percent_encoding::percent_decode_str(&title)
        .decode_utf8()
        .ok()?
        .to_string();
    Some((space.to_string(), title))
}

#[cfg(test)]
mod numbered_rows_tests {
    use crate::ConvertOptions;

    fn edit(storage: &str, from: &str, to: &str) -> (String, String) {
        let opts = ConvertOptions::default();
        let base = crate::storage_to_markdown(storage, &opts).unwrap();
        assert!(base.markdown.contains(from), "{}", base.markdown);
        let out = crate::markdown_to_storage_patched(
            storage,
            &base.block_map,
            &base.markdown,
            &base.markdown.replace(from, to),
            &opts,
        )
        .unwrap();
        (base.markdown, out)
    }

    const HEADED: &str = r#"<table data-number-column="true"><tbody><tr><th class="numberingColumn"></th><th><p>Step</p></th><th><p>Owner</p></th></tr><tr><td class="numberingColumn">1</td><td><p>Draft</p></td><td><p>Alice</p></td></tr><tr><td class="numberingColumn">2</td><td><p>Review</p></td><td><p>Bob</p></td></tr></tbody></table>"#;

    /// Row numbers are presentation: not a column in the Markdown, and an
    /// edited row gets its number cell back rather than a new data cell.
    #[test]
    fn row_numbers_are_not_a_column_and_come_back_on_an_edit() {
        let (markdown, out) = edit(HEADED, "Review", "Approve");
        assert!(!markdown.contains("| 1 "), "{markdown}");
        assert!(markdown.contains("| Step"), "{markdown}");
        assert!(
            out.contains(r#"<tr><td class="numberingColumn">2</td><td><p>Approve</p></td><td><p>Bob</p></td></tr>"#)
                || out.contains(r#"<tr><td class="numberingColumn">2</td><td>Approve</td><td>Bob</td></tr>"#),
            "{out}"
        );
        assert!(
            out.contains(r#"<tr><td class="numberingColumn">1</td><td><p>Draft</p>"#),
            "{out}"
        );

        // A row added at the end is numbered after the others.
        let opts = ConvertOptions::default();
        let base = crate::storage_to_markdown(HEADED, &opts).unwrap();
        let added = base.markdown.trim_end().to_string() + "\n| Ship | Carol |\n";
        let out = crate::markdown_to_storage_patched(
            HEADED,
            &base.block_map,
            &base.markdown,
            &added,
            &opts,
        )
        .unwrap();
        assert!(
            out.contains(r#"<tr><td class="numberingColumn">3</td><td"#),
            "{out}"
        );
    }

    /// An edited row keeps its cells' kinds: the first row of a table with no
    /// header row does not turn into headers, and a row header stays one.
    #[test]
    fn an_edited_row_keeps_its_cell_kinds() {
        let plain = "<table><tbody><tr><td><p>a</p></td><td><p>b</p></td></tr>\
                     <tr><td><p>c</p></td><td><p>d</p></td></tr></tbody></table>";
        let (_, out) = edit(plain, "| a ", "| A ");
        assert!(!out.contains("<th"), "{out}");
        assert!(out.contains("A"), "{out}");

        let row_headers = r#"<table data-number-column="true"><tbody><tr><td class="numberingColumn">1</td><th><p>Name</p></th><td><p>Carol</p></td></tr><tr><td class="numberingColumn">2</td><th><p>Team</p></th><td><p>Docs</p></td></tr></tbody></table>"#;
        let (_, out) = edit(row_headers, "Carol", "Dana");
        assert!(
            out.contains(r#"<tr><td class="numberingColumn">1</td><th"#),
            "{out}"
        );
        assert!(
            out.contains("Dana</p></td></tr>") || out.contains("Dana</td></tr>"),
            "{out}"
        );
        let (_, out) = edit(row_headers, "Docs", "Eng");
        assert!(
            out.contains(r#"<tr><td class="numberingColumn">2</td><th"#),
            "{out}"
        );
    }
}

#[cfg(test)]
mod layout_tests {
    use crate::ConvertOptions;

    const PAGE: &str = r#"<ac:layout><ac:layout-section ac:type="fixed-width" ac:breakout-mode="default"><ac:layout-cell><p>First.</p><p>Second.</p></ac:layout-cell></ac:layout-section><ac:layout-section ac:type="two_equal" ac:breakout-mode="default"><ac:layout-cell><p>Left.</p></ac:layout-cell><ac:layout-cell><p>Right.</p></ac:layout-cell></ac:layout-section><ac:layout-section ac:type="fixed-width" ac:breakout-mode="default"><ac:layout-cell><p>Last.</p></ac:layout-cell></ac:layout-section></ac:layout>"#;

    fn edit(from: &str, to: &str) -> (String, String) {
        let opts = ConvertOptions::default();
        let base = crate::storage_to_markdown(PAGE, &opts).unwrap();
        assert!(base.markdown.contains(from), "{}", base.markdown);
        let out = crate::markdown_to_storage_patched(
            PAGE,
            &base.block_map,
            &base.markdown,
            &base.markdown.replace(from, to),
            &opts,
        )
        .unwrap();
        (base.markdown, out)
    }

    /// A page Cloud wraps in a layout reads as Markdown, section by single-
    /// column section; a section of several columns stays a fence. Edits,
    /// deletions and additions keep the layout around them.
    #[test]
    fn single_column_layout_sections_read_as_markdown() {
        let (markdown, out) = edit("Second.", "Changed.");
        assert!(markdown.starts_with("First.\n\nSecond."), "{markdown}");
        assert!(
            markdown.contains("```confluence"),
            "the two columns: {markdown}"
        );
        assert!(markdown.contains("Last."), "{markdown}");
        // A regenerated block is followed by a newline, as anywhere.
        assert_eq!(out.replace('\n', ""), PAGE.replace("Second.", "Changed."));

        let (_, out) = edit("Second.\n\n", "");
        assert_eq!(out.replace('\n', ""), PAGE.replace("<p>Second.</p>", ""));
        let (_, out) = edit("Last.", "");
        assert!(
            out.replace('\n', "")
                .ends_with("<ac:layout-cell></ac:layout-cell></ac:layout-section></ac:layout>"),
            "{out}"
        );
        let (_, out) = edit("Last.", "Last.\n\nAdded.");
        assert!(
            out.contains("<p>Last.</p><p>Added.</p>\n</ac:layout-cell>")
                || out.contains("<p>Added.</p>"),
            "{out}"
        );
        crate::dom::check_well_formed(&out).unwrap();
    }
}

#[cfg(test)]
mod loss_tests {
    use crate::ConvertOptions;

    fn losses(storage: &str, from: &str, to: &str) -> Vec<String> {
        let opts = ConvertOptions::default();
        let base = crate::storage_to_markdown(storage, &opts).unwrap();
        assert!(base.markdown.contains(from), "{}", base.markdown);
        let edited = base.markdown.replace(from, to);
        crate::patch_losses(storage, &base.block_map, &base.markdown, &edited, &opts)
            .unwrap()
            .into_iter()
            .flat_map(|l| l.what)
            .collect()
    }

    /// What an edit loses is what the patched block no longer has: a row
    /// edited in a table keeps its column widths, and a cell's colour in an
    /// edited row is lost.
    #[test]
    fn losses_are_what_the_patch_drops() {
        let table = r##"<table><colgroup><col style="width: 40px;" /><col /></colgroup><tbody><tr><th><p>A</p></th><th><p>B</p></th></tr><tr><td data-highlight-colour="#ffe7e7"><p>one</p></td><td><p>two</p></td></tr><tr><td><p>three</p></td><td><p>four</p></td></tr></tbody></table>"##;
        assert!(
            losses(table, "| three", "| THREE").is_empty(),
            "the widths are kept"
        );
        assert_eq!(losses(table, "| one", "| ONE"), ["cell colour"]);
    }
}

#[cfg(test)]
mod title_tests {
    use crate::ConvertOptions;

    /// A link's and an image's title read as Markdown titles and go back
    /// as `title` and `ac:title`.
    #[test]
    fn link_and_image_titles_round_trip() {
        let opts = ConvertOptions {
            attachment_dir: ".Page".into(),
            ..Default::default()
        };
        let storage = r#"<p>See <a href="https://example.com/a" title="The A page">a</a> and <ac:image ac:alt="Chart" ac:title="Q3 \"draft\""><ri:attachment ri:filename="chart.png" /></ac:image>.</p>"#;
        let md = crate::storage_to_markdown(&storage.replace("\\\"", "&quot;"), &opts)
            .unwrap()
            .markdown;
        assert!(
            md.contains(r#"[a](https://example.com/a "The A page")"#),
            "{md}"
        );
        assert!(
            md.contains(r#"![Chart](.Page/chart.png "Q3 \"draft\"")"#),
            "{md}"
        );
        let back = crate::markdown_to_storage(&md, &opts).unwrap();
        assert!(
            back.contains(r#"<a href="https://example.com/a" title="The A page">a</a>"#),
            "{back}"
        );
        assert!(
            back.contains(r#"ac:title="Q3 &quot;draft&quot;""#),
            "{back}"
        );
        assert!(back.contains(r#"ac:alt="Chart""#), "{back}");
    }
}

#[cfg(test)]
mod panel_tests {
    use crate::ConvertOptions;

    /// A panel made in the Cloud editor carries `containerLevel`: it reads
    /// as an alert, and an edit keeps the parameter.
    #[test]
    fn an_editor_panel_is_an_alert_and_keeps_its_container_level() {
        let storage = r#"<ac:structured-macro ac:name="info" ac:schema-version="1" ac:macro-id="a1"><ac:parameter ac:name="containerLevel">1</ac:parameter><ac:rich-text-body><p>Read this first.</p></ac:rich-text-body></ac:structured-macro><p>Other.</p>"#;
        let opts = ConvertOptions::default();
        let base = crate::storage_to_markdown(storage, &opts).unwrap();
        assert!(base.markdown.starts_with("> [!NOTE]"), "{}", base.markdown);
        let edited = base
            .markdown
            .replace("Read this first.", "Read this second.");
        let out = crate::markdown_to_storage_patched(
            storage,
            &base.block_map,
            &base.markdown,
            &edited,
            &opts,
        )
        .unwrap();
        assert!(out.contains("Read this second."), "{out}");
        assert!(
            out.contains(r#"<ac:parameter ac:name="containerLevel">1</ac:parameter>"#),
            "{out}"
        );
    }
}

#[cfg(test)]
mod task_id_tests {
    use crate::ConvertOptions;

    /// A task ticked or edited keeps its id: Cloud does not give a task
    /// without one a new id, and its task reports lose track of it.
    #[test]
    fn a_toggled_task_keeps_its_id() {
        let storage = "<ac:task-list>\
            <ac:task><ac:task-id>7</ac:task-id><ac:task-uuid>4b2e-uuid</ac:task-uuid><ac:task-status>incomplete</ac:task-status><ac:task-body>Task one</ac:task-body></ac:task>\
            <ac:task><ac:task-id>8</ac:task-id><ac:task-uuid>9c1f-uuid</ac:task-uuid><ac:task-status>incomplete</ac:task-status><ac:task-body>Task three</ac:task-body></ac:task>\
            </ac:task-list>";
        let opts = ConvertOptions::default();
        let base = crate::storage_to_markdown(storage, &opts).unwrap();
        let edited = base
            .markdown
            .replace("- [ ] Task three", "- [x] Task three, done");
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
            out.contains("<ac:task><ac:task-id>8</ac:task-id><ac:task-uuid>9c1f-uuid</ac:task-uuid><ac:task-status>complete</ac:task-status>"),
            "{out}"
        );
        assert!(out.contains("<ac:task-id>7</ac:task-id>"), "{out}");
    }
}

#[cfg(test)]
mod smart_link_tests {
    use crate::ConvertOptions;

    /// A smart link (`data-card-appearance`: an inline card, a block card, an
    /// embed) reads as a link, and an edit of its paragraph keeps it a card.
    #[test]
    fn smart_links_stay_cards_through_an_edit() {
        let storage = r#"<p>See <a href="https://example.com/a" data-card-appearance="inline">https://example.com/a</a> and <a href="https://example.com/b">plain</a> now.</p><p><a href="https://example.com/c" data-card-appearance="block">https://example.com/c</a></p><p>Other.</p>"#;
        let opts = ConvertOptions::default();
        let base = crate::storage_to_markdown(storage, &opts).unwrap();
        let edited = base
            .markdown
            .replace(" now.", " today.")
            .replace("Other.", "Changed.");
        let edited = edited.replace("(https://example.com/c)", "(https://example.com/c) ");
        let out = crate::markdown_to_storage_patched(
            storage,
            &base.block_map,
            &base.markdown,
            &edited,
            &opts,
        )
        .unwrap();
        assert!(
            out.contains(r#"<a href="https://example.com/a" data-card-appearance="inline">"#),
            "{out}"
        );
        assert!(
            out.contains(r#"<a href="https://example.com/b">plain</a>"#),
            "{out}"
        );
        assert!(out.contains("today."), "{out}");
    }
}

#[cfg(test)]
mod emoji_tests {
    use crate::ConvertOptions;

    const STANDARD: &str = r#"<ac:emoticon ac:name="blue-star" ac:emoji-shortname=":smile:" ac:emoji-id="1f604" ac:emoji-fallback="😄"/>"#;
    const ATLASSIAN: &str = r#"<ac:emoticon ac:name="tick" ac:emoji-shortname=":check_mark:" ac:emoji-id="atlassian-check_mark" ac:emoji-fallback=":check_mark:"/>"#;
    const LEGACY: &str = r#"<ac:emoticon ac:name="smile"/>"#;

    fn edit(storage: &str, from: &str, to: &str) -> (String, String) {
        let opts = ConvertOptions::default();
        let base = crate::storage_to_markdown(storage, &opts).unwrap();
        assert!(base.markdown.contains(from), "{}", base.markdown);
        let out = crate::markdown_to_storage_patched(
            storage,
            &base.block_map,
            &base.markdown,
            &base.markdown.replace(from, to),
            &opts,
        )
        .unwrap();
        (base.markdown, out)
    }

    /// Cloud's `ac:name="blue-star"` is a placeholder: the emoji is the
    /// fallback (or the code point), and an edit of its paragraph puts the
    /// element back as it was — never 💙, never the bare character.
    #[test]
    fn cloud_emoji_read_as_themselves_and_survive_an_edit() {
        let storage = format!(
            "<p>Hi {STANDARD} and {LEGACY} and {ATLASSIAN} and {STANDARD} end.</p><p>Other.</p>"
        );
        let (markdown, out) = edit(&storage, "end.", "the end.");
        assert!(
            markdown.starts_with("Hi 😄 and 🙂 and ✅ and 😄 end."),
            "{markdown}"
        );
        assert!(!markdown.contains('💙'));
        assert!(
            out.starts_with(&format!(
                "<p>Hi {STANDARD} and {LEGACY} and {ATLASSIAN} and {STANDARD} the end.</p>"
            )),
            "{out}"
        );
    }

    /// An emoji typed into the paragraph stays a character; one deleted
    /// takes its element with it.
    #[test]
    fn a_typed_emoji_is_text_and_a_deleted_one_is_gone() {
        let storage = format!("<p>One {STANDARD} two.</p>");
        let (_, out) = edit(&storage, "One 😄 two.", "One two 😄 and 🚀.");
        assert_eq!(out.trim_end(), format!("<p>One two {STANDARD} and 🚀.</p>"));
        let (_, out) = edit(&storage, "One 😄 two.", "One two.");
        assert_eq!(out.trim_end(), "<p>One two.</p>");
    }

    /// A custom emoji has no character to show, so its block is kept as it is.
    #[test]
    fn a_custom_emoji_keeps_its_block() {
        let custom = r#"<ac:emoticon ac:name="blue-star" ac:emoji-shortname=":party-parrot:" ac:emoji-id="0f3c5bd8-8c1a-4c5e-9d5e-2a6f1b7c9e01" ac:emoji-fallback=":party-parrot:"/>"#;
        let opts = ConvertOptions::default();
        let base = crate::storage_to_markdown(&format!("<p>Yay {custom}</p>"), &opts).unwrap();
        assert!(
            base.markdown.starts_with("```confluence"),
            "{}",
            base.markdown
        );
    }
}

#[cfg(test)]
mod entity_tests {
    use crate::ConvertOptions;

    /// Every named entity storage may carry is read as its character, so an
    /// edit of its paragraph uploads the character, never `&amp;name;` — the
    /// entity's name shown as text. `&shy;` is not dropped.
    #[test]
    fn an_edited_paragraph_keeps_every_named_entity_as_its_character() {
        let opts = ConvertOptions::default();
        for (name, _) in crate::dom::NAMED_ENTITIES {
            let storage = format!("<p>left&{name};right</p><p>Other.</p>");
            let base = crate::storage_to_markdown(&storage, &opts).unwrap();
            let edited = base.markdown.replace("Other.", "Changed.");
            let out = crate::markdown_to_storage_patched(
                &storage,
                &base.block_map,
                &base.markdown,
                &edited.replace("left", "Left"),
                &opts,
            )
            .unwrap();
            assert!(!out.contains(&format!("&amp;{name};")), "&{name};: {out}");
            let text = crate::dom::unescape(&out);
            let expected = crate::dom::unescape(&format!("&{name};"));
            assert!(
                text.contains(&format!("Left{expected}right")) || *name == "nbsp",
                "&{name}; became {out}"
            );
        }
    }
}

#[cfg(test)]
mod page_link_tests {
    use crate::ConvertOptions;

    fn dc() -> ConvertOptions {
        let mut o = ConvertOptions {
            base_url: "https://wiki.corp".into(),
            space_key: "ENG".into(),
            ..Default::default()
        };
        o.link_targets.insert(
            "CH-200.5.md".into(),
            crate::PageTarget::Id("900000098561".into()),
        );
        o.link_targets
            .insert("WALL.md".into(), crate::PageTarget::Id("42".into()));
        o.page_titles.insert(
            "900000098561".into(),
            "CH-200.5. Подготовить план (v.1.1)".into(),
        );
        o.page_titles
            .insert("42".into(), "Разделы (с учетом всех примечаний)".into());
        o
    }

    fn patched(storage: &str, edit: (&str, &str)) -> String {
        let opts = ConvertOptions::default();
        let base = crate::storage_to_markdown(storage, &opts).unwrap();
        let edited = base.markdown.replace(edit.0, edit.1);
        assert_ne!(edited, base.markdown, "the edit applies: {}", base.markdown);
        crate::markdown_to_storage_patched(storage, &base.block_map, &base.markdown, &edited, &opts)
            .unwrap()
    }

    #[test]
    fn a_character_xml_forbids_is_refused_with_its_line() {
        let err =
            crate::markdown_to_storage("Fine.\n\nNot \u{1} fine.\n", &ConvertOptions::default())
                .unwrap_err();
        let text = err.to_string();
        assert!(text.contains("line 3") && text.contains("U+0001"), "{text}");
        assert!(crate::markdown_to_storage("Tab\there.\n", &ConvertOptions::default()).is_ok());
    }

    #[test]
    fn editing_one_cell_keeps_every_other_row_and_the_tables_own_markup() {
        let rows = [
            "<tr><th><p>Task</p></th><th><p>Owner</p></th></tr>",
            r#"<tr><td><p>Ship it</p></td><td><p><span style="color: red">Alice</span></p></td></tr>"#,
            r#"<tr><td style="background: #eee"><p>Test it</p></td><td><p>Bob</p></td></tr>"#,
        ];
        let storage = format!(
            r#"<table data-layout="wide"><colgroup><col style="width: 200px" /><col /></colgroup><tbody>{}</tbody></table>"#,
            rows.concat()
        );
        let out = patched(&storage, ("Ship it", "Ship it now"));
        assert!(out.starts_with(r#"<table data-layout="wide"><colgroup><col style="width: 200px" /><col /></colgroup><tbody>"#), "{out}");
        assert!(out.contains(rows[0]) && out.contains(rows[2]), "{out}");
        assert!(out.contains("Ship it now"), "{out}");
        assert!(
            !out.contains(rows[1]),
            "the edited row is regenerated: {out}"
        );
    }

    #[test]
    fn editing_one_item_keeps_every_other_item() {
        let items = [
            r#"<li><span style="color: red">first</span> item</li>"#,
            "<li>second item</li>",
            r#"<li>third <span style="color: blue">item</span></li>"#,
        ];
        let storage = format!("<ul>{}</ul>", items.concat());
        let out = patched(&storage, ("second item", "second item, edited"));
        assert_eq!(
            out.trim_end(),
            format!(
                "<ul>{}<li>second item, edited</li>{}</ul>",
                items[0], items[2]
            )
        );

        // An added item, and a removed one.
        let out = patched(&storage, ("- second item\n", "- second item\n- new one\n"));
        assert!(
            out.contains(items[0]) && out.contains(items[2]) && out.contains("<li>new one</li>"),
            "{out}"
        );
        let out = patched(&storage, ("- second item\n", ""));
        assert_eq!(out.trim_end(), format!("<ul>{}{}</ul>", items[0], items[2]));
    }

    #[test]
    fn an_anchored_page_link_survives_an_edit_beside_it() {
        let mut opts = ConvertOptions {
            base_url: "https://wiki.corp".into(),
            space_key: "DOCS".into(),
            ..Default::default()
        };
        opts.page_links
            .by_id
            .insert("1001".into(), "Runbook.md".into());
        opts.link_targets
            .insert("Runbook.md".into(), crate::PageTarget::Id("1001".into()));
        let storage = r#"<p>See <ac:link ac:anchor="Section One"><ri:page ri:content-id="1001"/><ac:plain-text-link-body><![CDATA[the section]]></ac:plain-text-link-body></ac:link> now.</p>"#;
        let base = crate::storage_to_markdown(storage, &opts).unwrap();
        assert!(
            base.markdown.contains("(Runbook.md#Section%20One)"),
            "{}",
            base.markdown
        );
        let edited = base.markdown.replace(" now.", " today.");
        let out = crate::markdown_to_storage_patched(
            storage,
            &base.block_map,
            &base.markdown,
            &edited,
            &opts,
        )
        .unwrap();
        assert!(
            out.contains(r#"<ac:link ac:anchor="Section One"><ri:page ri:content-id="1001" />"#),
            "{out}"
        );
        assert!(!out.contains("href="), "{out}");

        // A link within the page is an anchor link too.
        let out = crate::markdown_to_storage("[setup](#Setup)\n", &opts).unwrap();
        assert!(out.contains(r#"<ac:link ac:anchor="Setup">"#), "{out}");
        // An outside URL keeps its fragment as it is.
        let out = crate::markdown_to_storage("[x](https://example.com/a#b)\n", &opts).unwrap();
        assert!(out.contains(r#"href="https://example.com/a#b""#), "{out}");
    }

    #[test]
    fn page_links_go_by_server_title() {
        let out = crate::markdown_to_storage(
            "[CH-200.5. Подготовить план (v.1.1)](CH-200.5.md)\n",
            &dc(),
        )
        .unwrap();
        assert_eq!(
            out,
            r#"<p><ac:link><ri:page ri:content-title="CH-200.5. Подготовить план (v.1.1)" /></ac:link></p>"#
        );
        // The file name is truncated; the title is the server's.
        let out = crate::markdown_to_storage("see [the model](WALL.md)\n", &dc()).unwrap();
        assert!(
            out.contains(r#"ri:content-title="Разделы (с учетом всех примечаний)""#),
            "{out}"
        );
        assert!(
            out.contains("<![CDATA[the model]]>"),
            "a different label is kept: {out}"
        );
        assert!(!out.contains("content-id"), "{out}");
    }

    #[test]
    fn another_spaces_page_carries_its_space_key() {
        let out =
            crate::markdown_to_storage("[Spec](https://wiki.corp/display/DEV/Other+Page)\n", &dc())
                .unwrap();
        assert_eq!(
            out,
            r#"<p><ac:link><ri:page ri:space-key="DEV" ri:content-title="Other Page" /><ac:plain-text-link-body><![CDATA[Spec]]></ac:plain-text-link-body></ac:link></p>"#
        );
        let out = crate::markdown_to_storage(
            "[Mine](https://wiki.corp/display/ENG/Not%20Pulled)\n",
            &dc(),
        )
        .unwrap();
        assert!(
            out.contains(r#"<ri:page ri:content-title="Not Pulled" />"#),
            "{out}"
        );
    }

    /// What most Markdown editors write for a path with a space —
    /// `Team%20Handbook/Onboarding.md` — is the same link as the angle-bracket
    /// form, and so is an encoded non-ASCII letter: each is a page link.
    #[test]
    fn a_percent_encoded_link_is_the_same_page() {
        let mut o = dc();
        o.link_targets.insert(
            "Team Handbook/Onboarding.md".into(),
            crate::PageTarget::Id("900000098561".into()),
        );
        o.link_targets
            .insert("Café.md".into(), crate::PageTarget::Id("42".into()));
        o.attachment_dir = ".Page".into();
        for md in [
            "[x](Team%20Handbook/Onboarding.md)\n",
            "[x](<Team Handbook/Onboarding.md>)\n",
            "[x](Team%20Handbook/Onboarding.md#Next%20steps)\n",
        ] {
            let out = crate::markdown_to_storage(md, &o).unwrap();
            assert!(
                out.contains(r#"ri:content-title="CH-200.5. Подготовить план (v.1.1)""#),
                "{md}: {out}"
            );
            assert!(!out.contains("href="), "{md}: {out}");
        }
        let out = crate::markdown_to_storage("[x](Caf%C3%A9.md)\n", &o).unwrap();
        assert!(
            out.contains(r#"ri:content-title="Разделы (с учетом всех примечаний)""#),
            "{out}"
        );
        let out =
            crate::markdown_to_storage("[f](.Page/my%20file.txt) ![i](.Page/a%20b.png)\n", &o)
                .unwrap();
        assert!(
            out.contains(r#"<ri:attachment ri:filename="my file.txt" />"#),
            "{out}"
        );
        assert!(
            out.contains(r#"<ri:attachment ri:filename="a b.png" />"#),
            "{out}"
        );
    }

    /// Only a page whose title is not known is linked by id.
    #[test]
    fn a_page_of_unknown_title_is_linked_by_id() {
        let mut o = dc();
        o.page_titles.clear();
        let out = crate::markdown_to_storage("[x](CH-200.5.md)\n", &o).unwrap();
        assert!(
            out.contains(r#"<ri:page ri:content-id="900000098561" />"#),
            "{out}"
        );
    }
}

#[cfg(test)]
mod mention_link_tests {
    use crate::ConvertOptions;

    #[test]
    fn a_user_link_is_a_mention() {
        let out = crate::markdown_to_storage(
            "Ask [@Alice](user:ff8081) now\n",
            &ConvertOptions::default(),
        )
        .unwrap();
        assert_eq!(
            out,
            r#"<p>Ask <ac:link><ri:user ri:userkey="ff8081" /></ac:link> now</p>"#
        );
        let out = crate::markdown_to_storage(
            "[@Bo](user:account-id=5b10:ac)\n",
            &ConvertOptions::default(),
        )
        .unwrap();
        assert!(
            out.contains(r#"<ri:user ri:account-id="5b10:ac" />"#),
            "{out}"
        );
    }
}

#[cfg(test)]
mod inline_mark_tests {
    use crate::{ConvertOptions, InlineMark};

    fn opts() -> ConvertOptions {
        let mut o = ConvertOptions::default();
        for (r, id) in [("r7", "7"), ("r8", "8")] {
            o.inline_marks.insert(
                r.into(),
                InlineMark {
                    id: id.into(),
                    preview: String::new(),
                },
            );
        }
        o
    }

    fn gen(md: &str) -> String {
        crate::markdown_to_storage(md, &opts()).unwrap()
    }

    const M7: &str = r#"<ac:inline-comment-marker ac:ref="r7">"#;
    const M8: &str = r#"<ac:inline-comment-marker ac:ref="r8">"#;
    const E: &str = "</ac:inline-comment-marker>";

    #[test]
    fn a_mark_becomes_the_storage_marker() {
        assert_eq!(
            gen("a <!--c 7 note-->b<!--/c 7--> c\n"),
            format!("<p>a {M7}b{E} c</p>")
        );
    }

    /// A mark cannot open a line, so one on a line's first word is written a
    /// character in; the marker still covers the whole word — in a paragraph,
    /// a list item, a quoted line, after emphasis or a code span.
    #[test]
    fn a_mark_stepped_in_from_a_line_start_covers_the_whole_word() {
        assert_eq!(
            gen("s<!--c 7-->econd item<!--/c 7-->\n"),
            format!("<p>{M7}second item{E}</p>")
        );
        assert_eq!(
            gen("- first\n- s<!--c 7 note-->econd item<!--/c 7-->\n"),
            format!("<ul><li>first</li><li>{M7}second item{E}</li></ul>")
        );
        assert_eq!(
            gen("> q<!--c 7-->uote<!--/c 7-->\n"),
            format!("<blockquote><p>{M7}quote{E}</p></blockquote>")
        );
        assert_eq!(
            gen("**B<!--c 7-->old**<!--/c 7--> rest\n"),
            format!("<p><strong>{M7}Bold{E}</strong> rest</p>")
        );
        assert_eq!(
            gen("&<!--c 7-->amp<!--/c 7-->\n"),
            format!("<p>{M7}&amp;amp{E}</p>")
        );
        assert_eq!(
            gen("`x`<!--c 7--> y<!--/c 7-->\n"),
            format!("<p>{M7}<code>x</code> y{E}</p>")
        );
        // A mark further along the line is where it is.
        assert_eq!(
            gen("ab<!--c 7-->c<!--/c 7-->\n"),
            format!("<p>ab{M7}c{E}</p>")
        );
    }

    #[test]
    fn a_mark_across_emphasis_is_fragmented_so_the_xml_nests() {
        assert_eq!(
            gen("a <!--c 7-->b **c<!--/c 7--> d** e\n"),
            format!("<p>a {M7}b {E}<strong>{M7}c{E} d</strong> e</p>")
        );
        assert_eq!(
            gen("**a <!--c 7-->b** c<!--/c 7--> d\n"),
            format!("<p><strong>a {M7}b{E}</strong>{M7} c{E} d</p>")
        );
    }

    #[test]
    fn overlapping_marks_nest_by_fragmenting() {
        assert_eq!(
            gen("x <!--c 7-->a <!--c 8-->b<!--/c 7--> c<!--/c 8-->\n"),
            format!("<p>x {M7}a {M8}b{E}{E}{M8} c{E}</p>")
        );
    }

    #[test]
    fn a_mark_inside_a_link_label_stays_inside_the_link() {
        let out = gen("see [the <!--c 7-->docs<!--/c 7-->](https://x.test) now\n");
        assert_eq!(
            out,
            format!(r#"<p>see <a href="https://x.test">the {M7}docs{E}</a> now</p>"#)
        );
    }

    #[test]
    fn drafts_and_unknown_ids_emit_nothing() {
        assert_eq!(gen("a <!--c new ask-->b<!--/c new--> c\n"), "<p>a b c</p>");
        assert_eq!(gen("a <!--c 999-->b<!--/c 999--> c\n"), "<p>a b c</p>");
    }

    #[test]
    fn a_draft_written_at_a_line_start_is_still_a_paragraph() {
        assert_eq!(
            gen("<!--c new Is this right?-->The team<!--/c new--> owns it.\nSecond line.\n"),
            "<p>The team owns it. Second line.</p>"
        );
        // The repair steps the opener in a character; the marker still
        // covers the whole word.
        assert_eq!(
            gen("- <!--c 7-->item<!--/c 7-->\n"),
            format!("<ul><li>{M7}item{E}</li></ul>")
        );
    }

    #[test]
    fn a_mark_left_open_is_closed_at_the_block_end() {
        assert_eq!(
            gen("a <!--c 7-->b\n\nc\n"),
            format!("<p>a {M7}b{E}</p><p>c</p>")
        );
    }

    #[test]
    fn a_closer_alone_on_a_line_is_not_content() {
        assert_eq!(gen("a\n\n<!--/c 7-->\n\nb\n"), "<p>a</p><p>b</p>");
    }

    #[test]
    fn marks_never_reach_storage_verbatim() {
        for md in [
            "a <!--c 7-->b<!--/c 7-->\n",
            "<!--c new x-->a<!--/c new-->\n",
            "# <!--c 8-->T<!--/c 8-->\n",
            "| <!--c 7-->a<!--/c 7--> |\n| --- |\n| b |\n",
        ] {
            let out = gen(md);
            assert!(!out.contains("<!--c"), "{md:?} -> {out}");
            crate::dom::check_well_formed(&out).unwrap();
        }
    }
}

#[cfg(test)]
mod attachment_mapping_tests {
    use crate::ConvertOptions;

    fn opts() -> ConvertOptions {
        ConvertOptions {
            attachment_dir: ".Page".into(),
            base_url: "https://wiki.corp".into(),
            ..Default::default()
        }
    }

    /// Storage → Markdown → storage, for every way a page can point at a file.
    #[test]
    fn images_and_files_survive_the_round_trip() {
        let cases = [
            (
                "an attached image",
                "<p><ac:image><ri:attachment ri:filename=\"diagram.png\"/></ac:image></p>",
                "![](.Page/diagram.png)",
                "ri:attachment ri:filename=\"diagram.png\"",
            ),
            (
                "an external image",
                "<p><ac:image><ri:url ri:value=\"https://example.test/x.png\"/></ac:image></p>",
                "![](https://example.test/x.png)",
                "ri:url ri:value=\"https://example.test/x.png\"",
            ),
            (
                "a link to an attached file",
                "<p><ac:link><ri:attachment ri:filename=\"spec.pdf\"/>\
                 <ac:plain-text-link-body><![CDATA[the spec]]></ac:plain-text-link-body></ac:link></p>",
                "[the spec](.Page/spec.pdf)",
                "<ac:link><ri:attachment ri:filename=\"spec.pdf\" />",
            ),
        ];

        for (what, storage, expected_md, expected_back) in cases {
            let md = crate::storage_to_markdown(storage, &opts())
                .unwrap()
                .markdown;
            assert_eq!(md.trim(), expected_md, "{what}: markdown");

            let back = crate::markdown_to_storage(&md, &opts()).unwrap();
            assert!(back.contains(expected_back), "{what}: went back as {back}");
            assert!(
                !back.contains("<a href"),
                "{what} must not become a plain link: {back}"
            );
        }
    }

    #[test]
    fn an_alt_text_survives_in_both_directions() {
        let storage =
            "<p><ac:image ac:alt=\"Network diagram\"><ri:attachment ri:filename=\"net.png\"/>\
             </ac:image></p>";
        let md = crate::storage_to_markdown(storage, &opts())
            .unwrap()
            .markdown;
        assert_eq!(md.trim(), "![Network diagram](.Page/net.png)");

        let back = crate::markdown_to_storage(&md, &opts()).unwrap();
        assert!(back.contains(r#"ac:alt="Network diagram""#), "got {back}");
        assert!(back.contains(r#"ri:filename="net.png""#));
    }

    #[test]
    fn an_ordinary_external_link_is_still_a_plain_link() {
        let md = "See [the site](https://example.test/page) and [a peer](../Other.md).";
        let back = crate::markdown_to_storage(md, &opts()).unwrap();
        assert!(
            back.contains(r#"<a href="https://example.test/page">"#),
            "got {back}"
        );
        assert!(
            !back.contains("ri:attachment"),
            "only sidecar paths are attachments"
        );
    }

    #[test]
    fn a_filename_with_spaces_or_markup_characters_is_handled() {
        let storage = "<p><ac:link><ri:attachment ri:filename=\"quarterly report.pdf\"/>\
             <ac:plain-text-link-body><![CDATA[report]]></ac:plain-text-link-body></ac:link></p>";
        let md = crate::storage_to_markdown(storage, &opts())
            .unwrap()
            .markdown;
        assert!(md.contains("quarterly report.pdf"), "got {md}");

        let back = crate::markdown_to_storage(&md, &opts()).unwrap();
        assert!(
            back.contains(r#"ri:filename="quarterly report.pdf""#),
            "got {back}"
        );
    }
}
