//! Pretty-printing for storage format.
//!
//! Confluence hands out a page body as one enormous line. [`format()`] lays it out
//! for reading and editing without changing what the document says; [`minify`] takes
//! that layout back off, so two bodies can be compared without it.

use crate::dom::{self, Element, Node};
use crate::error::ConvertResult;

const INDENT: &str = "  ";

// `p`, `ac:link` and `ac:image` must stay out of here (ADR-0021#d14)
const BLOCK_CONTAINERS: &[&str] = &[
    "blockquote",
    "colgroup",
    "dd",
    "details",
    "div",
    "dl",
    "li",
    "ol",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
    "ac:layout",
    "ac:layout-cell",
    "ac:layout-section",
    "ac:rich-text-body",
    "ac:structured-macro",
    "ac:task",
    "ac:task-list",
];

const BLOCK_LEVEL: &[&str] = &[
    "address",
    "blockquote",
    "caption",
    "col",
    "colgroup",
    "dd",
    "details",
    "div",
    "dl",
    "dt",
    "figcaption",
    "figure",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "li",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
    "ac:layout",
    "ac:layout-cell",
    "ac:layout-section",
    "ac:parameter",
    "ac:plain-text-body",
    "ac:rich-text-body",
    "ac:task",
    "ac:task-body",
    "ac:task-id",
    "ac:task-list",
    "ac:task-status",
];

fn is_block_container(name: &str) -> bool {
    BLOCK_CONTAINERS.contains(&name)
}

fn is_block_level(el: &Element) -> bool {
    if el.name == "ac:structured-macro" {
        return crate::macros::macro_name(el) != Some("status");
    }
    BLOCK_LEVEL.contains(&el.name.as_str())
}

/// Lay out a storage fragment across lines, indented two spaces per level. Input that
/// does not parse is returned unchanged.
#[must_use]
pub fn format(src: &str) -> String {
    laid_out(src).unwrap_or_else(|_| src.to_string())
}

fn laid_out(src: &str) -> ConvertResult<String> {
    let nodes = dom::parse_fragment(src)?;
    if !breakable(&nodes, true) {
        return Ok(src.to_string());
    }
    let mut out = String::with_capacity(src.len() + src.len() / 8);
    for (i, node) in nodes.iter().filter(|n| !is_layout(n)).enumerate() {
        if i > 0 {
            out.push('\n');
        }
        write_node(node, src, 0, &mut out)?;
    }
    Ok(out)
}

/// Delete the whitespace [`format()`] is allowed to add. Two fragments with the same
/// `minify` differ only in ways no renderer can see. Input that does not parse is
/// returned unchanged.
#[must_use]
pub fn minify(src: &str) -> String {
    let minified = || {
        let nodes = dom::parse_fragment(src)?;
        let mut out = String::with_capacity(src.len());
        minify_level(&nodes, src, true, &mut out)?;
        ConvertResult::Ok(out)
    };
    minified().unwrap_or_else(|_| src.to_string())
}

fn breakable(nodes: &[Node], container: bool) -> bool {
    container
        && nodes.iter().any(|n| matches!(n, Node::Element(_)))
        && nodes.iter().all(|n| match n {
            Node::Element(el) => is_block_level(el),
            Node::Comment(_) => true,
            Node::Text(_) => is_layout(n),
            _ => false,
        })
}

fn write_node(node: &Node, src: &str, depth: usize, out: &mut String) -> ConvertResult<()> {
    match node {
        Node::Element(el) if breakable(&el.children, is_block_container(&el.name)) => {
            write_element(el, src, depth, out)?;
        }
        other => out.push_str(dom::source(src, other.span())?),
    }
    Ok(())
}

fn write_element(el: &Element, src: &str, depth: usize, out: &mut String) -> ConvertResult<()> {
    let (open, close) = tags(el, src)?;
    out.push_str(open);
    for child in el.children.iter().filter(|n| !is_layout(n)) {
        out.push('\n');
        indent(depth + 1, out);
        write_node(child, src, depth + 1, out)?;
    }
    if !close.is_empty() {
        out.push('\n');
        indent(depth, out);
        out.push_str(close);
    }
    Ok(())
}

fn minify_level(nodes: &[Node], src: &str, container: bool, out: &mut String) -> ConvertResult<()> {
    if !breakable(nodes, container) {
        if let (Some(first), Some(last)) = (nodes.first(), nodes.last()) {
            out.push_str(dom::source(src, (first.span().0, last.span().1))?);
        }
        return Ok(());
    }
    for node in nodes.iter().filter(|n| !is_layout(n)) {
        match node {
            Node::Element(el) => {
                let (open, close) = tags(el, src)?;
                out.push_str(open);
                minify_level(&el.children, src, is_block_container(&el.name), out)?;
                out.push_str(close);
            }
            other => out.push_str(dom::source(src, other.span())?),
        }
    }
    Ok(())
}

fn tags<'s>(el: &Element, src: &'s str) -> ConvertResult<(&'s str, &'s str)> {
    Ok(match (el.children.first(), el.children.last()) {
        (Some(first), Some(last)) => (
            dom::source(src, (el.span.0, first.span().0))?,
            dom::source(src, (last.span().1, el.span.1))?,
        ),
        _ => (dom::source(src, el.span)?, ""),
    })
}

fn indent(depth: usize, out: &mut String) {
    for _ in 0..depth {
        out.push_str(INDENT);
    }
}

// `&nbsp;` between blocks is a gap the page shows, not layout (ADR-0021#d14)
fn is_layout(node: &Node) -> bool {
    match node {
        Node::Text(c) => c.raw.chars().all(|c| c.is_ascii_whitespace()),
        Node::CData(c) => c.raw.chars().all(|c| c.is_ascii_whitespace()),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_body_gets_one_block_per_line() {
        assert_eq!(format("<p>a</p><p>b</p>"), "<p>a</p>\n<p>b</p>");
    }

    #[test]
    fn nested_containers_are_indented() {
        assert_eq!(
            format("<table><tbody><tr><td><p>1</p></td></tr></tbody></table>"),
            concat!(
                "<table>\n",
                "  <tbody>\n",
                "    <tr>\n",
                "      <td>\n",
                "        <p>1</p>\n",
                "      </td>\n",
                "    </tr>\n",
                "  </tbody>\n",
                "</table>"
            )
        );
    }

    #[test]
    fn a_macro_and_its_body_lay_out() {
        assert_eq!(
            format(concat!(
                r#"<ac:structured-macro ac:name="info" ac:schema-version="1">"#,
                r#"<ac:parameter ac:name="title">Heads up</ac:parameter>"#,
                "<ac:rich-text-body><p>Read this.</p></ac:rich-text-body>",
                "</ac:structured-macro>"
            )),
            concat!(
                "<ac:structured-macro ac:name=\"info\" ac:schema-version=\"1\">\n",
                "  <ac:parameter ac:name=\"title\">Heads up</ac:parameter>\n",
                "  <ac:rich-text-body>\n",
                "    <p>Read this.</p>\n",
                "  </ac:rich-text-body>\n",
                "</ac:structured-macro>"
            )
        );
    }

    #[test]
    fn inline_content_is_never_re_spaced() {
        for src in [
            "<p><strong>a</strong><em>b</em></p>",
            "<p>text <em>and</em> more</p>",
            "<li>an item <code>x</code></li>",
            "<td><code>a</code><code>b</code></td>",
            "<li><strong>a</strong><em>b</em></li>",
            "<div><em>a</em><em>b</em></div>",
            r#"<p><ac:structured-macro ac:name="status"><ac:parameter ac:name="title">Done</ac:parameter></ac:structured-macro></p>"#,
            r#"<ac:link><ri:page ri:content-title="Runbook" /><ac:plain-text-link-body><![CDATA[the runbook]]></ac:plain-text-link-body></ac:link>"#,
            r#"<ac:image ac:width="300"><ri:attachment ri:filename="c.png"/></ac:image>"#,
        ] {
            assert_eq!(format(src), src, "{src}");
        }
    }

    #[test]
    fn character_data_is_untouched() {
        let src = concat!(
            r#"<ac:structured-macro ac:name="code"><ac:plain-text-body>"#,
            "<![CDATA[fn a() {\n    b()\n}]]>",
            "</ac:plain-text-body></ac:structured-macro>"
        );
        assert_eq!(
            format(src),
            concat!(
                "<ac:structured-macro ac:name=\"code\">\n",
                "  <ac:plain-text-body><![CDATA[fn a() {\n    b()\n}]]></ac:plain-text-body>\n",
                "</ac:structured-macro>"
            )
        );
    }

    #[test]
    fn existing_layout_is_normalised_not_compounded() {
        let src = "<ac:layout>\n<ac:layout-section>\n<ac:layout-cell><p>x</p></ac:layout-cell>\n</ac:layout-section>\n</ac:layout>";
        let once = format(src);
        assert_eq!(
            once,
            concat!(
                "<ac:layout>\n",
                "  <ac:layout-section>\n",
                "    <ac:layout-cell>\n",
                "      <p>x</p>\n",
                "    </ac:layout-cell>\n",
                "  </ac:layout-section>\n",
                "</ac:layout>"
            )
        );
        assert_eq!(format(&once), once, "formatting is a fixed point");
    }

    #[test]
    fn comments_keep_their_own_line() {
        assert_eq!(
            format("<div><!-- why --><p>a</p></div>"),
            "<div>\n  <!-- why -->\n  <p>a</p>\n</div>"
        );
    }

    #[test]
    fn minify_undoes_exactly_what_format_added() {
        for src in [
            "<p>a</p><p>b</p>",
            "<table><tbody><tr><td><p>1</p></td></tr></tbody></table>",
            "<ac:layout>\n<ac:layout-section>\n<ac:layout-cell><p>x</p></ac:layout-cell>\n</ac:layout-section>\n</ac:layout>",
            "<p>text <em>and</em> more</p>",
            "<ul><li>a<ul><li>b</li></ul></li></ul>",
            "<!-- lead --><p>a</p>",
            "",
            "just text",
            "<p>unclosed",
        ] {
            assert_eq!(minify(&format(src)), minify(src), "{src:?}");
        }
    }

    #[test]
    fn a_non_breaking_space_between_blocks_is_kept() {
        let src = "<ac:layout-cell><p>a</p>&nbsp;<p>b</p></ac:layout-cell>";
        let out = format(src);
        assert!(out.contains("&nbsp;"), "{out}");
        assert_eq!(minify(&out), src);
    }

    #[test]
    fn minify_leaves_significant_whitespace_alone() {
        assert_eq!(minify("<p>a <em>b</em> c</p>"), "<p>a <em>b</em> c</p>");
        assert_eq!(minify("<p>  padded  </p>"), "<p>  padded  </p>");
    }

    #[test]
    fn degenerate_input_survives() {
        assert_eq!(format(""), "");
        assert_eq!(format("plain text"), "plain text");
        assert_eq!(format("<hr/>"), "<hr/>");
        assert_eq!(format("<p>unclosed"), "<p>unclosed");
        assert_eq!(format("</stray>"), "</stray>");
    }
}
