use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt::Write as _;

use comrak::nodes::{AstNode, ListType, NodeTableRow, NodeTaskItem, NodeValue};
use comrak::Arena;
use similar::{capture_diff_slices, Algorithm, DiffOp};

use crate::blockmap::{hash_text, slice_lines, BlockEntry, BlockKind, BlockMap};
use crate::cut;
use crate::dom;
use crate::error::{ConvertError, ConvertResult};
use crate::macros;
use crate::marks::{self, MarkId, Marker};
use crate::mdblock;
use crate::ConvertOptions;

pub const PRESERVED_LANG: &str = "confluence";

pub fn generate(markdown: &str, opts: &ConvertOptions) -> ConvertResult<String> {
    let body = generate_at(markdown, opts, 0, 0)?;
    dom::check_well_formed(&body)
        .map_err(|e| ConvertError::Generate(format!("generated body is not well-formed: {e}")))?;
    Ok(body)
}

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
    // A mark typed at a line start would open an HTML block (ADR-0021#d11)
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
    // Block by block, so an error names the Markdown line (ADR-0021#d20)
    for group in mdblock::groups(root, &markdown) {
        let Some(block) = group.first() else {
            continue;
        };
        // Generating recurses through the block (ADR-0021#d5)
        if group.iter().any(|b| depth_of(b) > dom::MAX_DEPTH) {
            let line = block.data.borrow().sourcepos.start.line + line_offset;
            return Err(ConvertError::Generate(format!(
                "line {line}: this block nests more than {} levels deep (quotes, lists or \
                 emphasis inside one another), which confed does not write",
                dom::MAX_DEPTH
            )));
        }
        let mut storage = String::new();
        if group.len() > 1 {
            let html = mdblock::group_text(&group, &markdown);
            g.html_block(html.trim_end(), &mut storage)?;
        } else {
            g.block(block, &mut storage)?;
        }
        if let Err(detail) = dom::check_well_formed(&storage) {
            let line = block.data.borrow().sourcepos.start.line + line_offset;
            return Err(ConvertError::Generate(format!(
                "line {line}: the storage written for this block is not well-formed ({detail})"
            )));
        }
        // The server refuses the whole body and names no line (SPEC-0004#s9)
        if let Some(c) = storage.chars().find(|c| forbidden_in_xml(*c)) {
            let line = block.data.borrow().sourcepos.start.line + line_offset;
            return Err(ConvertError::Generate(format!(
                "line {line}: the character U+{:04X} cannot be stored in a Confluence page; \
                 remove it",
                c as u32
            )));
        }
        out.push_str(&storage);
    }
    // A mark on a line's first word is written a character in (ADR-0021#d11)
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

fn step_opener_back(storage: &str, r: &str) -> String {
    let opener = marker_open(r);
    let stepped = storage.split_once(&opener).and_then(|(before, after)| {
        let (kept, unit) = split_last_unit(before)?;
        Some(format!("{kept}{opener}{unit}{after}"))
    });
    stepped.unwrap_or_else(|| storage.to_string())
}

fn split_last_unit(storage: &str) -> Option<(&str, &str)> {
    if storage.ends_with('>') {
        let (before, tag) = cut::at(storage, storage.rfind('<')?);
        return match tag.strip_prefix("</") {
            Some(closing) => {
                let name = closing.trim_end_matches('>');
                let opening = before.rfind(&format!("<{name}"))?;
                Some(cut::at(storage, opening))
            }
            None => tag.ends_with("/>").then_some((before, tag)),
        };
    }
    if storage.ends_with(';') {
        let reference = storage
            .rfind('&')
            .map(|ampersand| cut::at(storage, ampersand))
            .filter(|(_, entity)| entity.len() <= 33 && !entity.contains(char::is_whitespace));
        if reference.is_some() {
            return reference;
        }
    }
    let mut chars = storage.chars();
    chars.next_back()?;
    Some(cut::at(storage, chars.as_str().len()))
}

struct Generator<'a> {
    opts: &'a ConvertOptions,
    line_offset: usize,
    nesting: usize,
    // An open marker is closed and reopened around every element (SPEC-0004#s7)
    open_marks: RefCell<Vec<String>>,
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
            NodeValue::Heading(h) => {
                let level = h.level.clamp(1, 6);
                let _ = write!(out, "<h{level}>");
                self.inline_run(node, out)?;
                let _ = write!(out, "</h{level}>");
            }
            NodeValue::ThematicBreak(_) => out.push_str("<hr />"),
            NodeValue::CodeBlock(c) => {
                let info = c.info.trim();
                if info == PRESERVED_LANG {
                    let raw = c.literal.strip_suffix('\n').unwrap_or(&c.literal);
                    dom::check_well_formed(raw)
                        .map_err(|detail| ConvertError::InvalidPreservedBlock { line, detail })?;
                    out.push_str(raw);
                } else {
                    let lang = info.split_whitespace().next().unwrap_or("");
                    out.push_str(r#"<ac:structured-macro ac:name="code" ac:schema-version="1">"#);
                    if !lang.is_empty() {
                        push_parameter(out, "language", lang);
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
                    let close = match l.list_type {
                        ListType::Ordered if l.start != 1 => {
                            let _ = write!(out, r#"<ol start="{}">"#, l.start);
                            "</ol>"
                        }
                        ListType::Ordered => {
                            out.push_str("<ol>");
                            "</ol>"
                        }
                        ListType::Bullet => {
                            out.push_str("<ul>");
                            "</ul>"
                        }
                    };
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
                self.admonition(node, name, a.title.as_deref(), out)?;
            }
            NodeValue::Table(_) => self.table(node, out)?,
            NodeValue::HtmlBlock(h) => self.html_block(h.literal.trim_end(), out)?,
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
        if let NodeValue::TaskItem(ref state) = node.data.borrow().value {
            let mark = state.symbol.unwrap_or(' ');
            let _ = write!(out, "[{}] ", dom::escape_text(&mark.to_string()));
        }
        self.item_content(node, out)?;
        out.push_str("</li>");
        Ok(())
    }

    // The parser takes `- \[x\]` for a task as well (SPEC-0005#s3)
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

    fn item_content(&self, node: &'a AstNode<'a>, out: &mut String) -> ConvertResult<()> {
        let children: Vec<_> = node.children().collect();
        // A `<p>` here would be gone after the next round trip (ADR-0021#d13)
        if let [only] = children.as_slice() {
            if let NodeValue::HtmlBlock(h) = &only.data.borrow().value {
                let literal = h.literal.trim_end();
                if dom::check_well_formed(literal).is_err() {
                    let text = self.as_markdown(literal)?;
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
        title: Option<&str>,
        out: &mut String,
    ) -> ConvertResult<()> {
        let _ = write!(
            out,
            r#"<ac:structured-macro ac:name="{}" ac:schema-version="1">"#,
            dom::escape_attr(name)
        );
        // A bold first paragraph is body text, not a title (ADR-0021#d17)
        if let Some(title) = title.map(str::trim).filter(|title| !title.is_empty()) {
            push_parameter(out, "title", title);
        }
        out.push_str("<ac:rich-text-body>");
        self.blocks(node, out)?;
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
                let _ = write!(out, "<{tag}><p>");
                self.inline_run(cell, out)?;
                let _ = write!(out, "</p></{tag}>");
            }
            out.push_str("</tr>");
        }
        out.push_str("</tbody></table>");
        Ok(())
    }

    fn html_block(&self, literal: &str, out: &mut String) -> ConvertResult<()> {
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
                push_parameter(out, "title", title.trim());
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
        // What is not well-formed was never markup (ADR-0021#d13)
        match dom::check_well_formed(literal) {
            Ok(()) => out.push_str(literal),
            Err(_) => out.push_str(&self.as_markdown(literal)?),
        }
        Ok(())
    }

    // Every line, or each would come back here a level deeper (ADR-0021#d13)
    fn as_markdown(&self, literal: &str) -> ConvertResult<String> {
        let mut escaped = String::with_capacity(literal.len() + 16);
        for line in literal.split_inclusive('\n') {
            let (indent, body) = cut::prefix(line, |c| c == ' ');
            escaped.push_str(indent);
            if body.starts_with('<') {
                escaped.push('\\');
            }
            escaped.push_str(body);
        }
        escaped.push('\n');
        generate_at(&escaped, self.opts, self.line_offset, self.nesting + 1)
    }

    fn inlines(&self, parent: &'a AstNode<'a>, out: &mut String) -> ConvertResult<()> {
        let children: Vec<_> = parent.children().collect();
        let unbalanced = unbalanced_html(&children);
        for (index, child) in children.into_iter().enumerate() {
            if unbalanced.contains(&index) {
                if let NodeValue::HtmlInline(h) = &child.data.borrow().value {
                    out.push_str(&dom::escape_text(h));
                }
                continue;
            }
            self.inline(child, out)?;
        }
        Ok(())
    }

    // A marker never crosses a block in storage (SPEC-0004#s7)
    fn inline_run(&self, parent: &'a AstNode<'a>, out: &mut String) -> ConvertResult<()> {
        self.inlines(parent, out)?;
        let open = std::mem::take(&mut *self.open_marks.borrow_mut());
        for r in open.iter().rev() {
            emit_marker_close(out, r);
        }
        Ok(())
    }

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
            NodeValue::HtmlInline(h) if marks::parse_marker(h.trim()).is_some() => {
                self.mark(h, out);
            }
            NodeValue::HtmlInline(h) => match html_tag(h) {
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
                let saved = self.open_marks.borrow().clone();
                let mut alt = String::new();
                self.inlines(node, &mut alt)?;
                *self.open_marks.borrow_mut() = saved;
                out.push_str(&self.image(&l.url, &alt, &l.title));
            }
            _ => self.inlines(node, out)?,
        }
        Ok(())
    }

    fn link(&self, url: &str, label: &str) -> String {
        let url = unwrap_destination(url);

        // The rest of a sidecar path is a file name, `#` and all (ADR-0021#d21)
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

        if let Some(user) = self.opts.users.values().find(|u| u.profile_url == url) {
            return format!(
                r#"<ac:link><ri:user ri:{}="{}" /></ac:link>"#,
                user.id_attr,
                dom::escape_attr(&user.id_value)
            );
        }

        // Editors write `Team%20Handbook/…` for a path with a space (ADR-0021#d15)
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

        if let Some((space, title)) = display_url(&self.opts.base_url, &url) {
            let other = (space != self.opts.space_key).then_some(space.as_str());
            return page_link_by_title(&title, other, label);
        }

        format!(r#"<a href="{}">{}</a>"#, dom::escape_attr(&url), label)
    }

    fn titled_link(&self, url: &str, title: &str, label: &str) -> String {
        let link = self.link(url, label);
        if title.trim().is_empty() || !link.starts_with("<a href=\"") {
            return link;
        }
        match cut::before(&link, ">") {
            Some((tag, rest)) => {
                format!(r#"{tag} title="{}"{rest}"#, dom::escape_attr(title))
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
            let _ = write!(alt_attr, r#" ac:title="{}""#, dom::escape_attr(title));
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

    // A bare name in a link is a page, in an image a file (ADR-0021#d21)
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
        if url.contains('/') {
            None
        } else {
            Some(url.to_string())
        }
    }
}

pub fn patch(
    base_storage: &str,
    base_map: &BlockMap,
    base_markdown: &str,
    new_markdown: &str,
    opts: &ConvertOptions,
) -> ConvertResult<String> {
    Ok(patch_recording(base_storage, base_map, base_markdown, new_markdown, opts)?.0)
}

struct Regenerated {
    base_index: usize,
    base_len: usize,
    line: usize,
    storage: String,
}

struct Base<'a> {
    storage: &'a str,
    map: &'a BlockMap,
    markdown: &'a str,
}

impl<'a> Base<'a> {
    fn block(&self, index: usize) -> ConvertResult<&'a BlockEntry> {
        self.map
            .blocks
            .get(index)
            .ok_or_else(|| ConvertError::StaleBlockMap(format!("it has no block {index}")))
    }

    fn cut(&self, start: usize, end: usize) -> ConvertResult<&'a str> {
        self.storage.get(start..end).ok_or_else(|| {
            ConvertError::StaleBlockMap(format!("the storage has no bytes {start}..{end}"))
        })
    }

    fn block_start(&self, index: usize) -> usize {
        self.map
            .blocks
            .get(index)
            .map_or(self.storage.len(), |block| block.storage_span.0)
    }

    fn before_first(&self) -> ConvertResult<&'a str> {
        self.cut(0, self.block_start(0))
    }

    fn block_text(&self, index: usize) -> ConvertResult<String> {
        let (start, end) = self.block(index)?.md_span;
        Ok(slice_lines(self.markdown, start, end))
    }

    fn block_storage(&self, index: usize) -> ConvertResult<&'a str> {
        let (start, end) = self.block(index)?.storage_span;
        self.cut(start, end)
    }

    fn stretch(&self, index: usize, len: usize) -> ConvertResult<&'a str> {
        let (start, _) = self.block(index)?.storage_span;
        let (_, end) = self.block((index + len).saturating_sub(1))?.storage_span;
        self.cut(start, end)
    }

    fn gap_after(&self, index: usize) -> ConvertResult<&'a str> {
        let (_, end) = self.block(index)?.storage_span;
        self.cut(end, self.block_start(index + 1))
    }

    // Tags after a deleted block still close what they close (ADR-0021#d9)
    fn markup_after(&self, index: usize) -> ConvertResult<&'a str> {
        let gap = self.gap_after(index)?;
        Ok(if gap.contains('<') { gap } else { "" })
    }
}

struct Edited {
    ranges: Vec<(usize, usize)>,
    texts: Vec<String>,
}

impl Edited {
    fn new(markdown: &str) -> Self {
        let ranges = mdblock::split_blocks(markdown);
        let texts = ranges
            .iter()
            .map(|(start, end)| slice_lines(markdown, *start, *end))
            .collect();
        Self { ranges, texts }
    }

    fn first_line(&self, index: usize) -> usize {
        self.ranges.get(index).map_or(1, |range| range.0 + 1)
    }

    fn generate(
        &self,
        index: usize,
        len: usize,
        opts: &ConvertOptions,
        out: &mut String,
    ) -> ConvertResult<()> {
        let blocks = self.texts.iter().zip(&self.ranges).skip(index).take(len);
        for (text, range) in blocks.filter(|(text, _)| !text.trim().is_empty()) {
            out.push_str(&generate_at(text, opts, range.0, 0)?);
            out.push('\n');
        }
        Ok(())
    }
}

fn patch_recording(
    base_storage: &str,
    base_map: &BlockMap,
    base_markdown: &str,
    new_markdown: &str,
    opts: &ConvertOptions,
) -> ConvertResult<(String, Vec<Regenerated>)> {
    check_map_matches(base_storage, base_map, base_markdown)?;
    let base = Base {
        storage: base_storage,
        map: base_map,
        markdown: base_markdown,
    };
    let edited = Edited::new(&marks::normalize_line_starts(new_markdown));
    // The map of an older confed holds hashes of another kind (ADR-0021#d4)
    let base_hashes: Vec<String> = (0..base_map.len())
        .map(|index| Ok(hash_text(&base.block_text(index)?)))
        .collect::<ConvertResult<_>>()?;
    let edited_hashes: Vec<String> = edited.texts.iter().map(|text| hash_text(text)).collect();

    let mut out = String::with_capacity(base_storage.len());
    // What no block owns is kept, even a whole body of spacers (ADR-0021#d2)
    out.push_str(base.before_first()?);
    let mut deleted: Option<(usize, usize)> = None;
    let mut regenerated: Vec<Regenerated> = Vec::new();
    for change in capture_diff_slices(Algorithm::RawMyers, &base_hashes, &edited_hashes) {
        let mut generated = String::new();
        let (replaced, line) = match change {
            DiffOp::Equal { old_index, len, .. } => {
                deleted = None;
                for index in old_index..old_index + len {
                    out.push_str(base.block_storage(index)?);
                    out.push_str(base.gap_after(index)?);
                }
                continue;
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => {
                deleted = Some((old_index, old_len));
                for index in old_index..old_index + old_len {
                    out.push_str(base.markup_after(index)?);
                }
                continue;
            }
            DiffOp::Insert {
                new_index, new_len, ..
            } => {
                edited.generate(new_index, new_len, opts, &mut generated)?;
                (deleted.take(), edited.first_line(new_index))
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                let patched = (old_len == 1 && new_len == 1)
                    .then(|| patch_inside(&base, old_index, &edited, new_index, opts))
                    .flatten();
                if let Some(patched) = patched {
                    generated.push_str(&patched);
                    generated.push_str(base.gap_after(old_index)?);
                } else {
                    edited.generate(new_index, new_len, opts, &mut generated)?;
                    for index in old_index..old_index + old_len {
                        generated.push_str(base.markup_after(index)?);
                    }
                }
                (Some((old_index, old_len)), edited.first_line(new_index))
            }
        };
        let Some((base_index, base_len)) = replaced else {
            out.push_str(&generated);
            continue;
        };
        let storage = restore_unspellable(base.stretch(base_index, base_len)?, &generated)?;
        out.push_str(&storage);
        regenerated.push(Regenerated {
            base_index,
            base_len,
            line,
            storage,
        });
    }

    dom::check_well_formed(&out)
        .map_err(|e| ConvertError::Generate(format!("patched body is not well-formed: {e}")))?;
    Ok((out, regenerated))
}

// Markdown has no spelling for what these put back (ADR-0021#d8)
fn restore_unspellable(base: &str, generated: &str) -> ConvertResult<String> {
    let generated = restore_emoticons(base, generated)?;
    let generated = restore_cards(base, &generated);
    Ok(restore_container_level(base, &generated))
}

/// What an edit drops from one block, because Markdown has no spelling for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loss {
    /// 1-based line of the edited block in the new Markdown.
    pub line: usize,
    /// What the block loses, each named once: `text colour or font`, `styling on <td>`,
    /// `column widths`…
    pub what: Vec<String>,
}

/// What a patch from `base_markdown` to `new_markdown` will drop, for a warning before
/// it is sent: the blocks it regenerates whose storage holds more than Markdown can say.
///
/// # Errors
///
/// The errors of [`crate::markdown_to_storage_patched`], with the same arguments.
pub fn patch_losses(
    base_storage: &str,
    base_map: &BlockMap,
    base_markdown: &str,
    new_markdown: &str,
    opts: &ConvertOptions,
) -> ConvertResult<Vec<Loss>> {
    let (_, regenerated) =
        patch_recording(base_storage, base_map, base_markdown, new_markdown, opts)?;
    let base = Base {
        storage: base_storage,
        map: base_map,
        markdown: base_markdown,
    };
    let mut out = Vec::new();
    for Regenerated {
        base_index,
        base_len,
        line,
        storage,
    } in regenerated
    {
        let kept = lossy_in(&storage);
        let what: Vec<String> = lossy_in(base.stretch(base_index, base_len)?)
            .into_iter()
            .filter(|loss| !kept.contains(loss))
            .collect();
        if !what.is_empty() {
            out.push(Loss { line, what });
        }
    }
    Ok(out)
}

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

fn markdown_units(markdown: &str) -> Option<(String, Vec<String>)> {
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
    Some((kind, texts))
}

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
            None if child.is_blank() => {}
            _ => return None,
        }
    }
    Some((top.name.clone(), spans))
}

// Unchanged rows and items keep their bytes (ADR-0021#d7)
fn patch_inside(
    base: &Base<'_>,
    index: usize,
    edited: &Edited,
    new_index: usize,
    opts: &ConvertOptions,
) -> Option<String> {
    let kind = base.map.blocks.get(index)?.kind;
    if !matches!(
        kind,
        BlockKind::Table | BlockKind::List | BlockKind::TaskList
    ) {
        return None;
    }
    let storage = base.block_storage(index).ok()?;
    let new_text = edited.texts.get(new_index)?;
    let (base_kind, base_texts) = markdown_units(&base.block_text(index).ok()?)?;
    let (new_kind, new_texts) = markdown_units(new_text)?;
    let (base_tag, base_spans) = storage_units(storage)?;
    let generated = generate_at(new_text, opts, edited.ranges.get(new_index)?.0, 0).ok()?;
    let (new_tag, new_spans) = storage_units(&generated)?;
    if base_kind != new_kind
        || base_tag != new_tag
        || base_spans.len() != base_texts.len()
        || new_spans.len() != new_texts.len()
    {
        return None;
    }
    let (units_start, units_end) = (base_spans.first()?.0, base_spans.last()?.1);
    let cut_units = |storage: &str, spans: &[(usize, usize)]| -> Option<Vec<String>> {
        spans
            .iter()
            .map(|(start, end)| storage.get(*start..*end).map(str::to_string))
            .collect()
    };
    let base_units = cut_units(storage, &base_spans)?;
    let new_units = cut_units(&generated, &new_spans)?;
    let numbering = (kind == BlockKind::Table)
        .then(|| row_numbering(&base_units))
        .flatten();

    let mut out = String::with_capacity(storage.len());
    out.push_str(storage.get(..units_start)?);
    for change in capture_diff_slices(Algorithm::RawMyers, &base_texts, &new_texts) {
        if let DiffOp::Equal { .. } = change {
            out.extend(
                base_units
                    .get(change.old_range())?
                    .iter()
                    .map(String::as_str),
            );
            continue;
        }
        let replaced = change.old_range();
        let units = change
            .new_range()
            .zip(new_units.get(change.new_range())?)
            .enumerate();
        for (offset, (new_unit, unit)) in units {
            let base_unit = Some(replaced.start + offset).filter(|i| replaced.contains(i));
            match kind {
                BlockKind::Table => {
                    let base_row =
                        base_unit.unwrap_or(replaced.start.max(1).min(base_units.len() - 1));
                    let number = numbering
                        .and_then(|shift| i64::try_from(new_unit).ok()?.checked_add(shift));
                    let own = base_unit.is_some();
                    out.push_str(&row_like(unit, base_units.get(base_row)?, own, number)?);
                }
                BlockKind::TaskList => match base_unit {
                    // Cloud gives an edited task no new id (SPEC-0004#s4)
                    Some(base_unit) => {
                        out.push_str(&task_like(unit, base_units.get(base_unit)?));
                    }
                    None => out.push_str(unit),
                },
                _ => out.push_str(unit),
            }
        }
    }
    out.push_str(storage.get(units_end..)?);
    dom::check_well_formed(&out).ok()?;
    Some(out)
}

fn task_like(generated: &str, base_task: &str) -> String {
    let element = |raw: &str, name: &str| -> Option<String> {
        let open = format!("<ac:{name}>");
        let close = format!("</ac:{name}>");
        let (_, from_element) = cut::before(raw, &open)?;
        let (element, _) = cut::through(from_element, &close)?;
        Some(element.to_string())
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

fn row_numbering(rows: &[String]) -> Option<i64> {
    rows.iter().enumerate().find_map(|(index, row)| {
        let cells = row_cells(row)?;
        let first = cells.first()?;
        let number = first
            .numbering
            .then(|| first.text.trim().parse::<i64>().ok())
            .flatten()?;
        number.checked_sub(i64::try_from(index).ok()?)
    })
}

struct RowCell {
    span: (usize, usize),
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

// Markdown's header row would make headers of data cells (ADR-0021#d7)
fn row_like(generated: &str, base_row: &str, own: bool, number: Option<i64>) -> Option<String> {
    let (Some(cells), Some(base)) = (row_cells(generated), row_cells(base_row)) else {
        return Some(generated.to_string());
    };
    let base_numbering = base.first().filter(|c| c.numbering);
    let kinds: Vec<&str> = base
        .iter()
        .filter(|c| !c.numbering)
        .map(|c| c.tag.as_str())
        .collect();
    let Some(first) = cells.first() else {
        return Some(generated.to_string());
    };
    let mut out = String::with_capacity(generated.len() + 48);
    out.push_str(generated.get(..first.span.0)?);
    match (base_numbering, number) {
        (Some(cell), _) if own => out.push_str(base_row.get(cell.span.0..cell.span.1)?),
        (Some(cell), Some(n)) => {
            let tag = if n > 0 { "td" } else { cell.tag.as_str() };
            let _ = write!(out, r#"<{tag} class="numberingColumn">{n}</{tag}>"#);
        }
        _ => {}
    }
    let mut cursor = first.span.0;
    for (i, cell) in cells.iter().enumerate() {
        out.push_str(generated.get(cursor..cell.span.0)?);
        let raw = generated.get(cell.span.0..cell.span.1)?;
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
            let rest = raw.strip_prefix(&open).unwrap_or(raw);
            let _ = match rest.strip_suffix(&close) {
                Some(body) => write!(out, "<{want}{body}</{want}>"),
                None => write!(out, "<{want}{rest}"),
            };
        }
        cursor = cell.span.1;
    }
    out.push_str(generated.get(cursor..)?);
    Some(out)
}

fn forbidden_in_xml(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{8}' | '\u{B}' | '\u{C}' | '\u{E}'..='\u{1F}' | '\u{FFFE}' | '\u{FFFF}')
}

// The Cloud editor puts it on every panel (SPEC-0004#s4)
fn restore_container_level(base: &str, generated: &str) -> String {
    const OPEN: &str = r#"<ac:parameter ac:name="containerLevel">"#;
    if !base.contains(OPEN) || generated.contains(OPEN) {
        return generated.to_string();
    }
    let trimmed = base.trim_start();
    if !trimmed.starts_with("<ac:structured-macro") {
        return generated.to_string();
    }
    let parameter = cut::before(base, OPEN)
        .and_then(|(_, from_parameter)| cut::through(from_parameter, "</ac:parameter>"));
    let Some((parameter, _)) = parameter else {
        return generated.to_string();
    };
    let (lead, body) = cut::prefix(generated, char::is_whitespace);
    if !body.starts_with("<ac:structured-macro") {
        return generated.to_string();
    }
    let Some((open, rest)) = cut::through(body, ">") else {
        return generated.to_string();
    };
    format!("{lead}{open}{parameter}{rest}")
}

// Markdown has no spelling for a card (SPEC-0004#s6)
fn restore_cards(base: &str, generated: &str) -> String {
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

    if !base.contains("data-card-appearance") {
        return generated.to_string();
    }
    let Ok(nodes) = dom::parse_fragment(base) else {
        return generated.to_string();
    };
    let mut found = Vec::new();
    collect(&nodes, &mut found);
    let mut out = String::with_capacity(generated.len() + found.len() * 32);
    let mut rest = generated;
    while let Some((before, from_tag)) = cut::before(rest, "<a href=\"") {
        out.push_str(before);
        let (tag, after) = cut::prefix(from_tag, |c| c != '>');
        let href = tag
            .strip_prefix("<a href=\"")
            .and_then(|t| t.strip_suffix('"'))
            .map(dom::unescape);
        let card = href.and_then(|href| {
            let index = found.iter().position(|(known, _)| *known == href)?;
            Some(found.remove(index).1)
        });
        out.push_str(tag);
        if let Some(card) = card {
            let _ = write!(
                out,
                r#" data-card-appearance="{}""#,
                dom::escape_attr(&card)
            );
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

fn restore_emoticons(base: &str, generated: &str) -> ConvertResult<String> {
    fn collect(
        nodes: &[dom::Node],
        base: &str,
        found: &mut Vec<(String, String)>,
    ) -> ConvertResult<()> {
        for node in nodes {
            let dom::Node::Element(el) = node else {
                continue;
            };
            if el.local() == "emoticon" && el.name.starts_with("ac:") {
                if let Some(text) = macros::emoticon_text(el) {
                    found.push((text, dom::source(base, el.span)?.to_string()));
                }
            }
            collect(&el.children, base, found)?;
        }
        Ok(())
    }

    if !base.contains("emoticon") {
        return Ok(generated.to_string());
    }
    let Ok(nodes) = dom::parse_fragment(base) else {
        return Ok(generated.to_string());
    };
    let mut found = Vec::new();
    collect(&nodes, base, &mut found)?;
    let mut out = String::with_capacity(generated.len() + found.len() * 64);
    let mut code = 0usize;
    let mut rest = generated;
    loop {
        let mut chars = rest.chars();
        let Some(ch) = chars.next() else {
            break;
        };
        if rest.starts_with("<![CDATA[") {
            let (cdata, after) = cut::through(rest, "]]>").unwrap_or((rest, ""));
            out.push_str(cdata);
            rest = after;
            continue;
        }
        if ch == '<' {
            let (tag, after) = cut::through(rest, ">").unwrap_or((rest, ""));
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
            rest = after;
            continue;
        }
        let hit = (code == 0)
            .then(|| {
                found
                    .iter()
                    .enumerate()
                    .find_map(|(index, (text, _))| Some((index, rest.strip_prefix(text.as_str())?)))
            })
            .flatten();
        if let Some((index, after)) = hit {
            out.push_str(&found.remove(index).1);
            rest = after;
        } else {
            out.push(ch);
            rest = chars.as_str();
        }
    }
    Ok(out)
}

// Patching with a wrong map would corrupt the page unseen (ADR-0021#d6)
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

fn push_parameter(out: &mut String, name: &str, value: &str) {
    let _ = write!(
        out,
        r#"<ac:parameter ac:name="{name}">{}</ac:parameter>"#,
        dom::escape_text(value)
    );
}

fn emit_marker_close(out: &mut String, r: &str) {
    let open = marker_open(r);
    if out.ends_with(&open) {
        out.truncate(out.len() - open.len());
    } else {
        out.push_str(MARKER_CLOSE);
    }
}

fn first_comment(s: &str) -> &str {
    let s = s.trim_start();
    cut::through(s, "-->").map_or(s, |(comment, _)| comment)
}

fn cdata(body: &str) -> String {
    format!("<![CDATA[{}]]>", body.replace("]]>", "]]]]><![CDATA[>"))
}

fn cdata_text(label: &str) -> String {
    cdata(&strip_tags(label))
}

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

fn split_details(literal: &str) -> Option<(String, String)> {
    let l = literal.trim();
    if !l.starts_with("<details") {
        return None;
    }
    let (_, summary) = cut::before(l, "<summary")?;
    let (_, from_title) = summary.split_once('>')?;
    let (title, rest) = from_title.split_once("</summary>")?;
    let body = match rest.rsplit_once("</details>") {
        Some((body, _)) => body,
        None if l.contains("</details>") => return None,
        None => rest,
    };
    Some((title.to_string(), body.to_string()))
}

// Counted without recursion, which it guards (ADR-0021#d5)
fn depth_of<'a>(node: &'a AstNode<'a>) -> usize {
    let mut deepest = 0;
    let mut pending = vec![(node, 1usize)];
    while let Some((next, depth)) = pending.pop() {
        deepest = deepest.max(depth);
        pending.extend(next.children().map(|c| (c, depth + 1)));
    }
    deepest
}

#[derive(Debug, PartialEq)]
enum HtmlTag {
    Open(String),
    Close(String),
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

// `Vec<T>` in prose would be an element that never closes (ADR-0021#d13)
fn unbalanced_html<'a>(children: &[&'a AstNode<'a>]) -> HashSet<usize> {
    let mut unbalanced = HashSet::new();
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
                Some(at) => unbalanced.extend(open.drain(at..).skip(1).map(|(j, _)| j)),
                None => {
                    unbalanced.insert(i);
                }
            },
            HtmlTag::Whole => {}
        }
    }
    unbalanced.extend(open.into_iter().map(|(j, _)| j));
    unbalanced
}

// Data Center resolves a page link by title alone (SPEC-0004#s8)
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

    #[test]
    fn a_line_that_only_looked_like_html_is_read_as_markdown() {
        assert_eq!(
            gen("</u>\n[link](https://example.com)\n"),
            "<p>&lt;/u&gt; <a href=\"https://example.com\">link</a></p>"
        );
        assert_eq!(gen("- </u>\n"), "<ul><li>&lt;/u&gt;</li></ul>");
    }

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

    #[test]
    fn unclosed_inline_html_goes_up_as_text() {
        assert_eq!(gen("Use Vec<T> here.\n"), "<p>Use Vec&lt;T&gt; here.</p>");
        assert_eq!(gen("a <b>bold\n"), "<p>a &lt;b&gt;bold</p>");
        assert_eq!(gen("stray </u> close\n"), "<p>stray &lt;/u&gt; close</p>");
        assert_eq!(
            gen("**Map<K, V>**\n"),
            "<p><strong>Map&lt;K, V&gt;</strong></p>"
        );
        assert_eq!(gen("<u>Vec<T></u>\n"), "<p><u>Vec&lt;T&gt;</u></p>");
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

    mod numbered_rows {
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

        #[test]
        fn an_edited_row_keeps_its_cell_kinds() {
            let plain = "<table><tbody><tr><td><p>a</p></td><td><p>b</p></td></tr>\
                     <tr><td><p>c</p></td><td><p>d</p></td></tr></tbody></table>";
            let (_, out) = edit(plain, "| a ", "| A ");
            assert!(!out.contains("<th"), "{out}");
            assert!(out.contains('A'), "{out}");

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

    mod layout {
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

        #[test]
        fn single_column_layout_sections_read_as_markdown() {
            let (markdown, out) = edit("Second.", "Changed.");
            assert!(markdown.starts_with("First.\n\nSecond."), "{markdown}");
            assert!(
                markdown.contains("```confluence"),
                "the two columns: {markdown}"
            );
            assert!(markdown.contains("Last."), "{markdown}");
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

    mod loss {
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

    mod title {
        use crate::ConvertOptions;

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

    mod panel {
        use crate::ConvertOptions;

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

    mod task_id {
        use crate::ConvertOptions;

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

    mod smart_link {
        use crate::ConvertOptions;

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

    mod emoji {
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

        #[test]
        fn a_typed_emoji_is_text_and_a_deleted_one_is_gone() {
            let storage = format!("<p>One {STANDARD} two.</p>");
            let (_, out) = edit(&storage, "One 😄 two.", "One two 😄 and 🚀.");
            assert_eq!(out.trim_end(), format!("<p>One two {STANDARD} and 🚀.</p>"));
            let (_, out) = edit(&storage, "One 😄 two.", "One two.");
            assert_eq!(out.trim_end(), "<p>One two.</p>");
        }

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

    mod entity {
        use crate::ConvertOptions;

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

    mod page_link {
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
            crate::markdown_to_storage_patched(
                storage,
                &base.block_map,
                &base.markdown,
                &edited,
                &opts,
            )
            .unwrap()
        }

        #[test]
        fn a_character_xml_forbids_is_refused_with_its_line() {
            let err = crate::markdown_to_storage(
                "Fine.\n\nNot \u{1} fine.\n",
                &ConvertOptions::default(),
            )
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

            let out = patched(&storage, ("- second item\n", "- second item\n- new one\n"));
            assert!(
                out.contains(items[0])
                    && out.contains(items[2])
                    && out.contains("<li>new one</li>"),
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
                out.contains(
                    r#"<ac:link ac:anchor="Section One"><ri:page ri:content-id="1001" />"#
                ),
                "{out}"
            );
            assert!(!out.contains("href="), "{out}");

            let out = crate::markdown_to_storage("[setup](#Setup)\n", &opts).unwrap();
            assert!(out.contains(r#"<ac:link ac:anchor="Setup">"#), "{out}");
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
            let out = crate::markdown_to_storage(
                "[Spec](https://wiki.corp/display/DEV/Other+Page)\n",
                &dc(),
            )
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

    mod mention_link {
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

    mod inline_mark {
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

    mod attachment_mapping {
        use crate::ConvertOptions;

        fn opts() -> ConvertOptions {
            ConvertOptions {
                attachment_dir: ".Page".into(),
                base_url: "https://wiki.corp".into(),
                ..Default::default()
            }
        }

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
}
