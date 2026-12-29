use crate::dom::{Element, Node};

pub fn macro_name(el: &Element) -> Option<&str> {
    if el.name == "ac:structured-macro" || el.local() == "structured-macro" {
        el.attr_local("name")
    } else {
        None
    }
}

pub fn macro_params(el: &Element) -> Vec<(String, String)> {
    el.child_elements()
        .filter(|c| c.local() == "parameter")
        .map(|c| {
            (
                c.attr_local("name").unwrap_or_default().to_string(),
                c.text(),
            )
        })
        .collect()
}

pub fn macro_param<'a>(params: &'a [(String, String)], name: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

pub fn param_is_inert(value: &str) -> bool {
    let v = value.trim();
    v.is_empty() || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("none")
}

pub fn plain_text_body(el: &Element) -> Option<String> {
    el.child_elements()
        .find(|c| c.local() == "plain-text-body")
        .map(|c| c.text())
}

pub fn rich_text_body(el: &Element) -> Option<&Element> {
    el.child_elements().find(|c| c.local() == "rich-text-body")
}

// Four macros write back as themselves, a panel cannot (ADR-0021#d17)
pub fn admonition_to_alert(name: &str) -> Option<&'static str> {
    match name {
        "info" => Some("NOTE"),
        "note" => Some("IMPORTANT"),
        "tip" => Some("TIP"),
        "warning" => Some("WARNING"),
        "panel" => Some("NOTE"),
        _ => None,
    }
}

pub fn alert_to_admonition(alert: &str) -> &'static str {
    match alert.to_ascii_uppercase().as_str() {
        "TIP" => "tip",
        "WARNING" | "CAUTION" => "warning",
        "IMPORTANT" => "note",
        _ => "info",
    }
}

pub fn is_admonition(name: &str) -> bool {
    matches!(name, "info" | "note" | "warning" | "tip" | "panel")
}

pub const TOC_MARKER: &str = "<!-- confed:toc -->";

const EMOTICONS: &[(&str, &str)] = &[
    ("smile", "\u{1f642}"),
    ("sad", "\u{1f641}"),
    ("cheeky", "\u{1f61c}"),
    ("laugh", "\u{1f604}"),
    ("wink", "\u{1f609}"),
    ("thumbs-up", "\u{1f44d}"),
    ("thumbs-down", "\u{1f44e}"),
    ("information", "\u{2139}\u{fe0f}"),
    ("tick", "\u{2705}"),
    ("cross", "\u{274c}"),
    ("warning", "\u{26a0}\u{fe0f}"),
    ("plus", "\u{2795}"),
    ("minus", "\u{2796}"),
    ("question", "\u{2753}"),
    ("light-on", "\u{1f4a1}"),
    ("light-off", "\u{1f50c}"),
    ("yellow-star", "\u{2b50}"),
    ("red-star", "\u{2764}\u{fe0f}"),
    ("green-star", "\u{1f49a}"),
    ("blue-star", "\u{1f499}"),
    ("heart", "\u{2764}\u{fe0f}"),
    ("broken-heart", "\u{1f494}"),
];

pub fn emoticon(name: &str) -> Option<&'static str> {
    EMOTICONS.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
}

// On Cloud `ac:name` may be a placeholder (SPEC-0004#s3)
pub fn emoticon_text(el: &Element) -> Option<String> {
    let attr = |name: &str| {
        el.attr_local(name)
            .map(crate::dom::unescape)
            .filter(|v| !v.trim().is_empty())
    };
    if let Some(fallback) = attr("emoji-fallback").filter(|f| !f.is_ascii()) {
        return Some(fallback);
    }
    if let Some(text) = attr("emoji-id").as_deref().and_then(code_points) {
        return Some(text);
    }
    let cloud = ["emoji-id", "emoji-shortname", "emoji-fallback"]
        .iter()
        .any(|a| attr(a).is_some());
    let name = el.attr_local("name")?;
    if cloud && name == "blue-star" {
        return None;
    }
    emoticon(name).map(str::to_string)
}

fn code_points(id: &str) -> Option<String> {
    id.split('-')
        .map(|part| {
            (4..=6)
                .contains(&part.len())
                .then(|| u32::from_str_radix(part, 16).ok())
                .flatten()
                .and_then(char::from_u32)
        })
        .collect()
}

// Markdown has no place for a width or a border (ADR-0021#d3)
fn image_attrs_are_expressible(el: &Element) -> bool {
    el.attrs.iter().all(|(k, v)| {
        let local = k.split_once(':').map(|(_, l)| l).unwrap_or(k);
        matches!(local, "alt" | "title") || param_is_inert(v)
    })
}

fn is_known_html(local: &str) -> bool {
    matches!(
        local,
        "p" | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "strong"
            | "b"
            | "em"
            | "i"
            | "del"
            | "s"
            | "strike"
            | "u"
            | "ins"
            | "sub"
            | "sup"
            | "code"
            | "tt"
            | "br"
            | "hr"
            | "span"
            | "a"
            | "ul"
            | "ol"
            | "li"
            | "blockquote"
            | "table"
            | "thead"
            | "tbody"
            | "tfoot"
            | "tr"
            | "th"
            | "td"
            | "colgroup"
            | "col"
            | "img"
            | "time"
    )
}

fn is_known_ac(local: &str) -> bool {
    matches!(
        local,
        "image"
            | "link"
            | "link-body"
            | "plain-text-link-body"
            | "emoticon"
            | "task-list"
            | "task"
            | "task-id"
            | "task-uuid"
            | "task-status"
            | "task-body"
            | "inline-comment-marker"
            | "attachment"
            | "url"
            | "page"
            | "user"
            | "parameter"
            | "plain-text-body"
            | "rich-text-body"
    )
}

pub fn macro_is_renderable(el: &Element, name: &str) -> bool {
    let params = macro_params(el);
    match name {
        "code" | "noformat" => params
            .iter()
            .all(|(k, v)| k == "language" || param_is_inert(v)),
        // The Cloud editor puts `containerLevel` on every panel (SPEC-0004#s4)
        n if is_admonition(n) => params
            .iter()
            .all(|(k, v)| k == "title" || k == "containerLevel" || param_is_inert(v)),
        "expand" => params
            .iter()
            .all(|(k, v)| k == "title" || param_is_inert(v)),
        "status" => params
            .iter()
            .all(|(k, v)| k == "title" || k == "colour" || k == "color" || param_is_inert(v)),
        "toc" => params.iter().all(|(_, v)| param_is_inert(v)),
        _ => false,
    }
}

fn is_block_tag(el: &Element) -> bool {
    if let Some(name) = macro_name(el) {
        return name != "status";
    }
    let prefixed = el.name.contains(':');
    matches!(
        (prefixed, el.local()),
        (
            false,
            "ul" | "ol"
                | "li"
                | "table"
                | "blockquote"
                | "hr"
                | "div"
                | "pre"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
        ) | (true, "task-list")
    )
}

// A GFM table is a rectangle of inline content (ADR-0021#d3)
pub fn table_is_simple(table: &Element) -> bool {
    let mut rows = 0usize;
    let mut ok = true;
    walk_table(table, &mut rows, &mut ok);
    ok && rows > 0
}

fn walk_table(el: &Element, rows: &mut usize, ok: &mut bool) {
    for child in el.child_elements() {
        match child.local() {
            "thead" | "tbody" | "tfoot" => walk_table(child, rows, ok),
            "tr" => {
                *rows += 1;
                for cell in child.child_elements() {
                    if !matches!(cell.local(), "td" | "th") {
                        continue;
                    }
                    for attr in ["colspan", "rowspan"] {
                        if let Some(v) = cell.attr_local(attr) {
                            if v.trim() != "1" && !v.trim().is_empty() {
                                *ok = false;
                            }
                        }
                    }
                    if !cell_is_inline(cell) {
                        *ok = false;
                    }
                }
            }
            "table" => *ok = false,
            _ => {}
        }
    }
}

fn cell_is_inline(cell: &Element) -> bool {
    let mut paragraphs = 0;
    for child in cell.child_elements() {
        if child.local() == "p" && !child.name.contains(':') {
            paragraphs += 1;
            if paragraphs > 1 || contains_block(child) {
                return false;
            }
        } else if is_block_tag(child) || contains_block(child) {
            return false;
        }
    }
    true
}

fn contains_block(el: &Element) -> bool {
    el.child_elements()
        .any(|c| is_block_tag(c) || contains_block(c))
}

// Styling may be lost on an edit, content may not (ADR-0021#d3)
pub fn renderable(el: &Element) -> bool {
    let local = el.local();
    let known = match el.name.split_once(':').map(|(p, _)| p) {
        Some("ac") | Some("ri") => match macro_name(el) {
            Some(name) => macro_is_renderable(el, name),
            None => match local {
                "emoticon" => emoticon_text(el).is_some(),
                "image" => image_attrs_are_expressible(el),
                other => is_known_ac(other),
            },
        },
        Some(_) => false,
        None if local == "table" => return table_is_simple(el),
        None => is_known_html(local),
    };
    if !known {
        return false;
    }
    if matches!(macro_name(el), Some("code") | Some("noformat")) {
        return true;
    }
    el.children.iter().all(|c| match c {
        Node::Element(child) => renderable(child),
        Node::Raw(_) => false,
        _ => true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::parse_fragment;

    fn el(src: &str) -> Element {
        parse_fragment(src).unwrap()[0]
            .as_element()
            .unwrap()
            .clone()
    }

    #[test]
    fn code_macro_language_is_renderable() {
        let e = el(
            r#"<ac:structured-macro ac:name="code"><ac:parameter ac:name="language">rust</ac:parameter><ac:plain-text-body><![CDATA[fn main(){}]]></ac:plain-text-body></ac:structured-macro>"#,
        );
        assert!(renderable(&e));
        assert_eq!(macro_param(&macro_params(&e), "language"), Some("rust"));
        assert_eq!(plain_text_body(&e).as_deref(), Some("fn main(){}"));
    }

    #[test]
    fn code_macro_with_unmapped_param_is_preserved() {
        let e = el(
            r#"<ac:structured-macro ac:name="code"><ac:parameter ac:name="collapse">true</ac:parameter><ac:plain-text-body><![CDATA[x]]></ac:plain-text-body></ac:structured-macro>"#,
        );
        assert!(!renderable(&e));
    }

    #[test]
    fn inert_params_do_not_force_preservation() {
        let e = el(
            r#"<ac:structured-macro ac:name="code"><ac:parameter ac:name="collapse">false</ac:parameter><ac:parameter ac:name="theme"></ac:parameter><ac:plain-text-body><![CDATA[x]]></ac:plain-text-body></ac:structured-macro>"#,
        );
        assert!(renderable(&e));
    }

    #[test]
    fn unknown_macro_is_never_renderable() {
        let e = el(
            r#"<ac:structured-macro ac:name="jira"><ac:parameter ac:name="key">PROJ-1</ac:parameter></ac:structured-macro>"#,
        );
        assert!(!renderable(&e));
    }

    #[test]
    fn unknown_macro_nested_in_a_paragraph_taints_the_block() {
        let e = el(
            r#"<p>see <ac:structured-macro ac:name="jira"><ac:parameter ac:name="key">P-1</ac:parameter></ac:structured-macro> please</p>"#,
        );
        assert!(!renderable(&e));
    }

    #[test]
    fn inline_styling_is_accepted_lossiness() {
        let e = el(r#"<p><span style="color: rgb(255,0,0);">red</span></p>"#);
        assert!(renderable(&e));
    }

    #[test]
    fn alert_mapping() {
        assert_eq!(admonition_to_alert("info"), Some("NOTE"));
        assert_eq!(admonition_to_alert("note"), Some("IMPORTANT"));
        assert_eq!(admonition_to_alert("tip"), Some("TIP"));
        assert_eq!(admonition_to_alert("warning"), Some("WARNING"));
        assert_eq!(admonition_to_alert("panel"), Some("NOTE"));
        assert_eq!(admonition_to_alert("jira"), None);

        assert_eq!(alert_to_admonition("NOTE"), "info");
        assert_eq!(alert_to_admonition("TIP"), "tip");
        assert_eq!(alert_to_admonition("WARNING"), "warning");
        assert_eq!(alert_to_admonition("CAUTION"), "warning");
        assert_eq!(alert_to_admonition("IMPORTANT"), "note");
    }

    #[test]
    fn simple_tables_are_recognised() {
        assert!(table_is_simple(&el(
            "<table><tbody><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></tbody></table>"
        )));
        assert!(table_is_simple(&el(
            "<table><tbody><tr><td><p>one</p></td><td><p><strong>two</strong></p></td></tr></tbody></table>"
        )));
        assert!(table_is_simple(&el(
            r#"<table><tbody><tr><td><p><a href="x">l</a> <ac:emoticon ac:name="tick"/></p></td></tr></tbody></table>"#
        )));
        assert!(table_is_simple(&el(
            r#"<table><tbody><tr><td colspan="1">x</td></tr></tbody></table>"#
        )));
        assert!(table_is_simple(&el(
            "<table><thead><tr><th>A</th></tr></thead><tbody><tr><td>1</td></tr></tbody></table>"
        )));
    }

    #[test]
    fn complex_tables_are_rejected() {
        for src in [
            r#"<table><tbody><tr><td colspan="2">wide</td></tr></tbody></table>"#,
            r#"<table><tbody><tr><td rowspan="3">tall</td></tr></tbody></table>"#,
            "<table><tbody><tr><td><ul><li>a</li></ul></td></tr></tbody></table>",
            "<table><tbody><tr><td><p><ul><li>a</li></ul></p></td></tr></tbody></table>",
            "<table><tbody><tr><td><p>one</p><p>two</p></td></tr></tbody></table>",
            r#"<table><tbody><tr><td><ac:structured-macro ac:name="code"><ac:plain-text-body><![CDATA[x]]></ac:plain-text-body></ac:structured-macro></td></tr></tbody></table>"#,
            "<table><tbody><tr><td><table><tbody><tr><td>x</td></tr></tbody></table></td></tr></tbody></table>",
            "<table><tbody></tbody></table>",
        ] {
            assert!(!table_is_simple(&el(src)), "should be complex: {src}");
        }
    }

    #[test]
    fn a_status_lozenge_in_a_cell_keeps_the_table_simple() {
        assert!(table_is_simple(&el(
            r#"<table><tbody><tr><td><p><ac:structured-macro ac:name="status"><ac:parameter ac:name="title">OK</ac:parameter></ac:structured-macro></p></td></tr></tbody></table>"#
        )));
    }

    #[test]
    fn emoticons_map_to_unicode() {
        assert_eq!(emoticon("smile"), Some("\u{1f642}"));
        assert_eq!(emoticon("thumbs-up"), Some("\u{1f44d}"));
        assert_eq!(emoticon("no-such-emoticon"), None);
    }
}
