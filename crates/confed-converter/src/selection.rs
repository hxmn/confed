//! Where an inline comment's text sits, the way Confluence counts it.
//!
//! Creating an inline comment names a selection by its text and which occurrence is
//! meant. [`select`] and [`select_spaces_folded`] find both in a page's storage,
//! for Data Center and for Cloud.

use crate::dom::{self, Element, Node};
use crate::error::ConvertResult;

const OPAQUE: &[&str] = &[
    "parameter",
    "plain-text-body",
    "plain-text-link-body",
    "placeholder",
    "emoticon",
    "image",
    "task-id",
    "task-status",
    "adf-attribute",
];

const BLOCKS: &[&str] = &[
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "li",
    "td",
    "th",
    "tr",
    "pre",
    "blockquote",
    "div",
    "table",
    "ul",
    "ol",
    "br",
    "hr",
    "rich-text-body",
    "structured-macro",
    "task",
    "task-body",
    "layout-cell",
    "layout-section",
];

const SEPARATOR: char = '\n';

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct PageText {
    pub text: String,
    pub hidden: String,
}

pub(crate) fn page_text(storage: &str) -> ConvertResult<PageText> {
    let nodes = dom::parse_fragment(storage)?;
    let mut out = PageText::default();
    walk(&nodes, false, &mut out);
    Ok(out)
}

fn walk(nodes: &[Node], hidden: bool, out: &mut PageText) {
    for node in nodes {
        match node {
            Node::Text(c) => {
                // The server's text keeps U+00A0 (SPEC-0003#s1)
                let text = dom::unescape(&c.raw.replace("&nbsp;", "\u{a0}"));
                if hidden {
                    out.hidden.push_str(&text);
                } else {
                    out.text
                        .extend(text.chars().map(|ch| if ch == '\n' { ' ' } else { ch }));
                }
            }
            Node::CData(c) => {
                out.hidden.push_str(&c.raw);
                out.hidden.push(SEPARATOR);
            }
            Node::Element(el) => element(el, hidden, out),
            _ => {}
        }
    }
}

fn element(el: &Element, hidden: bool, out: &mut PageText) {
    let local = el.local();
    let block = BLOCKS.contains(&local);
    if block {
        out.text.push(SEPARATOR);
    }
    walk(&el.children, hidden || OPAQUE.contains(&local), out);
    if block {
        out.text.push(SEPARATOR);
    }
}

/// A selection as the server wants it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    /// The page's own text for the chosen occurrence, with the non-breaking spaces it
    /// has there even if the caller typed plain ones.
    pub text: String,
    /// 0-based index among occurrences of exactly `text`.
    pub match_index: usize,
    /// How many times exactly `text` occurs in the page text.
    pub match_count: usize,
}

/// Why a text cannot be the selection of an inline comment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectionError {
    /// The text is not page text.
    NotFound {
        /// It occurs inside macro parameters or code, where Confluence cannot
        /// anchor a comment.
        in_macro: bool,
    },
    /// More than one occurrence, and none was picked.
    Ambiguous {
        /// Each occurrence in brackets with a little text around it, to pick from.
        contexts: Vec<String>,
    },
    /// The occurrence picked is outside `1..=count`.
    OutOfRange {
        /// How many occurrences there are.
        count: usize,
    },
    /// The text spans a block boundary or is empty.
    Invalid,
}

/// Find `needle` in a page's storage and describe it as Data Center expects.
///
/// `occurrence` is 1-based; spaces and non-breaking spaces count as the same.
///
/// # Errors
///
/// [`ConvertError::Parse`](crate::ConvertError::Parse) when the storage cannot be
/// read. Text that cannot be selected is the inner [`SelectionError`].
pub fn select(
    storage: &str,
    needle: &str,
    occurrence: Option<usize>,
) -> ConvertResult<Result<Selection, SelectionError>> {
    let page = page_text(storage)?;
    Ok(select_in(&page, needle, occurrence))
}

/// [`select`] for Cloud, whose text has plain spaces where the page has non-breaking
/// ones.
///
/// # Errors
///
/// The errors of [`select`].
pub fn select_spaces_folded(
    storage: &str,
    needle: &str,
    occurrence: Option<usize>,
) -> ConvertResult<Result<Selection, SelectionError>> {
    // Cloud refuses a selection with U+00A0 in it (SPEC-0002#s1)
    let mut page = page_text(storage)?;
    page.text = page.text.replace('\u{a0}', " ");
    Ok(select_in(&page, &needle.replace('\u{a0}', " "), occurrence))
}

pub(crate) fn select_in(
    page: &PageText,
    needle: &str,
    occurrence: Option<usize>,
) -> Result<Selection, SelectionError> {
    let needle = needle.trim();
    if needle.is_empty() || needle.contains(SEPARATOR) {
        return Err(SelectionError::Invalid);
    }
    let text: Vec<char> = page.text.chars().collect();
    let needle: Vec<char> = needle.chars().map(fold_space).collect();
    let found = find_loose(&text, &needle);
    let start = match (occurrence, found.as_slice()) {
        (_, []) => {
            let hidden: Vec<char> = page.hidden.chars().collect();
            let in_macro = !find_loose(&hidden, &needle).is_empty();
            return Err(SelectionError::NotFound { in_macro });
        }
        (Some(n), all) => n
            .checked_sub(1)
            .and_then(|index| all.get(index).copied())
            .ok_or(SelectionError::OutOfRange { count: all.len() })?,
        (None, [only]) => *only,
        (None, all) => {
            let contexts = all
                .iter()
                .map(|start| context(&text, *start, needle.len()))
                .collect();
            return Err(SelectionError::Ambiguous { contexts });
        }
    };
    let selected: String = text.iter().skip(start).take(needle.len()).collect();
    let offset: usize = text.iter().take(start).map(|c| c.len_utf8()).sum();
    // The server counts the string it is sent, not the one typed (SPEC-0003#s1)
    let exact: Vec<usize> = page
        .text
        .match_indices(&selected)
        .map(|(at, _)| at)
        .collect();
    let match_index = exact.iter().position(|&at| at == offset).unwrap_or(0);
    Ok(Selection {
        text: selected,
        match_index,
        match_count: exact.len(),
    })
}

fn fold_space(c: char) -> char {
    if c == '\u{a0}' {
        ' '
    } else {
        c
    }
}

fn find_loose(text: &[char], needle: &[char]) -> Vec<usize> {
    let mut found = Vec::new();
    let mut free_from = 0;
    for (start, window) in text.windows(needle.len()).enumerate() {
        let matches = || {
            window
                .iter()
                .copied()
                .map(fold_space)
                .eq(needle.iter().copied())
        };
        if start >= free_from && matches() {
            found.push(start);
            free_from = start + needle.len();
        }
    }
    found
}

fn context(text: &[char], start: usize, len: usize) -> String {
    let clean = |chars: &mut dyn Iterator<Item = &char>| {
        let part: String = chars.collect();
        part.replace(SEPARATOR, " ").trim().to_string()
    };
    let skipped = start.saturating_sub(20);
    let before = clean(&mut text.iter().skip(skipped).take(start - skipped));
    let found: String = text.iter().skip(start).take(len).collect();
    let after = clean(&mut text.iter().skip(start + len).take(20));
    format!("…{before} [{found}] {after}…")
}

/// Every inline comment in a storage body, as `(marker ref, text)`, in order of first
/// appearance. A comment split into several markers is one entry.
///
/// # Errors
///
/// [`ConvertError::Parse`](crate::ConvertError::Parse) when the storage cannot be
/// read.
pub fn marker_refs(storage: &str) -> ConvertResult<Vec<(String, String)>> {
    fn visit(nodes: &[Node], out: &mut Vec<(String, String)>) {
        for node in nodes {
            let Node::Element(el) = node else { continue };
            if el.local() == "inline-comment-marker" {
                if let Some(r) = el.attr_local("ref") {
                    let text = el.text();
                    match out.iter_mut().find(|(known, _)| known == r) {
                        Some((_, joined)) => joined.push_str(&text),
                        None => out.push((r.to_string(), text)),
                    }
                }
            }
            visit(&el.children, out);
        }
    }

    let nodes = dom::parse_fragment(storage)?;
    let mut out: Vec<(String, String)> = Vec::new();
    visit(&nodes, &mut out);
    Ok(out)
}

/// Remove one comment's `ac:inline-comment-marker` wrappers from storage, keeping what
/// they enclose: for checking that creating a comment changed nothing else.
///
/// # Errors
///
/// [`ConvertError::Parse`](crate::ConvertError::Parse) when the storage cannot be
/// read.
pub fn strip_marker(storage: &str, marker_ref: &str) -> ConvertResult<String> {
    const CLOSE: &str = "</ac:inline-comment-marker>";

    fn visit(
        nodes: &[Node],
        src: &str,
        marker_ref: &str,
        cuts: &mut Vec<(usize, usize)>,
    ) -> ConvertResult<()> {
        for node in nodes {
            let Node::Element(el) = node else { continue };
            if el.local() == "inline-comment-marker" && el.attr_local("ref") == Some(marker_ref) {
                let (start, end) = el.span;
                let element = dom::source(src, el.span)?;
                let open = element.split_inclusive('>').next().unwrap_or(element);
                if open.ends_with("/>") {
                    cuts.push((start, end));
                } else {
                    cuts.push((start, start + open.len()));
                    if element.ends_with(CLOSE) {
                        cuts.push((end - CLOSE.len(), end));
                    }
                }
            }
            visit(&el.children, src, marker_ref, cuts)?;
        }
        Ok(())
    }

    let nodes = dom::parse_fragment(storage)?;
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    visit(&nodes, storage, marker_ref, &mut cuts)?;
    cuts.sort_unstable();
    let mut out = String::with_capacity(storage.len());
    let mut cursor = 0;
    for (start, end) in cuts {
        out.push_str(dom::source(storage, (cursor, start))?);
        cursor = end;
    }
    out.push_str(dom::source(storage, (cursor, storage.len()))?);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_selections_fold_non_breaking_spaces() {
        let storage = "<p>Team&nbsp;Handbook and Team Handbook and Team\u{a0}Handbook</p>";
        let sel = select_spaces_folded(storage, "Team Handbook", Some(2))
            .unwrap()
            .unwrap();
        assert_eq!(sel.text, "Team Handbook");
        assert_eq!((sel.match_index, sel.match_count), (1, 3));
        let sel = select(storage, "Team Handbook", Some(1)).unwrap().unwrap();
        assert_eq!(
            sel.text, "Team\u{a0}Handbook",
            "Data Center gets the page's own character"
        );
    }

    fn sel(storage: &str, needle: &str, occ: Option<usize>) -> Result<Selection, SelectionError> {
        select(storage, needle, occ).unwrap()
    }

    #[test]
    fn a_unique_phrase_is_index_zero_of_one() {
        let s = sel("<p>Фраза 1.</p><p>Фраза 2.</p>", "Фраза 2.", None).unwrap();
        assert_eq!(
            s,
            Selection {
                text: "Фраза 2.".into(),
                match_index: 0,
                match_count: 1
            }
        );
    }

    #[test]
    fn a_non_breaking_space_in_the_page_is_matched_by_a_space_and_sent_as_is() {
        let s = sel(
            "<ol><li><p>1.&nbsp;Фраза 2.</p></li></ol>",
            "1. Фраза",
            None,
        )
        .unwrap();
        assert_eq!(s.text, "1.\u{a0}Фраза");
        assert_eq!((s.match_index, s.match_count), (0, 1));
        let s = sel("<p>a\u{a0}b</p>", "a b", None).unwrap();
        assert_eq!(s.text, "a\u{a0}b");
    }

    #[test]
    fn the_count_is_over_the_exact_text_sent() {
        let storage = "<p>a b</p><p>a&nbsp;b</p><p>a&nbsp;b</p>";
        let s = sel(storage, "a b", Some(3)).unwrap();
        assert_eq!(
            s,
            Selection {
                text: "a\u{a0}b".into(),
                match_index: 1,
                match_count: 2
            }
        );
        let s = sel(storage, "a b", Some(1)).unwrap();
        assert_eq!(
            s,
            Selection {
                text: "a b".into(),
                match_index: 0,
                match_count: 1
            }
        );
    }

    #[test]
    fn text_across_inline_formatting_is_one_run() {
        let s = sel(
            "<p>see <strong>bold</strong> text</p>",
            "see bold text",
            None,
        )
        .unwrap();
        assert_eq!(s.match_count, 1);
        let s = sel("<p>run <code>confed</code> now</p>", "run confed", None).unwrap();
        assert_eq!(s.text, "run confed");
    }

    #[test]
    fn existing_markers_do_not_split_the_text() {
        let storage =
            "<p>a <ac:inline-comment-marker ac:ref=\"x\">b c</ac:inline-comment-marker> d</p>";
        assert!(sel(storage, "a b c d", None).is_ok());
    }

    #[test]
    fn table_cells_are_text_but_never_joined() {
        let storage = "<table><tbody><tr><td>left</td><td>right</td></tr></tbody></table>";
        assert!(sel(storage, "left", None).is_ok());
        assert_eq!(
            sel(storage, "leftright", None),
            Err(SelectionError::NotFound { in_macro: false })
        );
    }

    #[test]
    fn paragraphs_are_never_joined() {
        assert_eq!(
            sel("<p>one</p><p>two</p>", "one two", None),
            Err(SelectionError::NotFound { in_macro: false })
        );
        assert_eq!(
            sel("<p>one</p><p>two</p>", "one\ntwo", None),
            Err(SelectionError::Invalid)
        );
    }

    #[test]
    fn macro_parameters_and_code_are_not_selectable() {
        let storage = "<ac:structured-macro ac:name=\"code\"><ac:parameter ac:name=\"title\">Setup</ac:parameter><ac:plain-text-body><![CDATA[make all]]></ac:plain-text-body></ac:structured-macro>";
        assert_eq!(
            sel(storage, "Setup", None),
            Err(SelectionError::NotFound { in_macro: true })
        );
        assert_eq!(
            sel(storage, "make all", None),
            Err(SelectionError::NotFound { in_macro: true })
        );
    }

    #[test]
    fn rich_text_inside_a_macro_is_page_text() {
        let storage = "<ac:structured-macro ac:name=\"info\"><ac:rich-text-body><p>Read this.</p></ac:rich-text-body></ac:structured-macro>";
        assert!(sel(storage, "Read this.", None).is_ok());
    }

    #[test]
    fn repeated_text_needs_an_occurrence() {
        let storage = "<p>team one</p><p>team two</p>";
        match sel(storage, "team", None) {
            Err(SelectionError::Ambiguous { contexts }) => {
                assert_eq!(contexts.len(), 2);
                assert!(contexts[1].contains("[team] two"), "{contexts:?}");
            }
            other => panic!("{other:?}"),
        }
        let s = sel(storage, "team", Some(2)).unwrap();
        assert_eq!((s.match_index, s.match_count), (1, 2));
        assert_eq!(
            sel(storage, "team", Some(3)),
            Err(SelectionError::OutOfRange { count: 2 })
        );
    }

    #[test]
    fn entities_are_decoded() {
        let s = sel("<p>R&amp;D &mdash; ok</p>", "R&D — ok", None).unwrap();
        assert_eq!(s.text, "R&D — ok");
    }

    #[test]
    fn markers_are_listed_with_their_text() {
        let storage = "<p><ac:inline-comment-marker ac:ref=\"a\">Фраза</ac:inline-comment-marker> 3.<strong><ac:inline-comment-marker ac:ref=\"a\">!</ac:inline-comment-marker></strong> <ac:inline-comment-marker ac:ref=\"b\">x</ac:inline-comment-marker></p>";
        assert_eq!(
            marker_refs(storage).unwrap(),
            vec![
                ("a".to_string(), "Фраза!".to_string()),
                ("b".to_string(), "x".to_string())
            ]
        );
    }

    #[test]
    fn stripping_a_marker_restores_the_storage() {
        let before = "<p>a <strong>b</strong> c</p>";
        let after = "<p>a <ac:inline-comment-marker ac:ref=\"r1\">(</ac:inline-comment-marker><strong><ac:inline-comment-marker ac:ref=\"r1\">b</ac:inline-comment-marker></strong> c</p>";
        assert_eq!(
            strip_marker(after, "r1").unwrap(),
            before.replace("a <", "a (<")
        );
        let other = "<p><ac:inline-comment-marker ac:ref=\"keep\">x</ac:inline-comment-marker></p>";
        assert_eq!(strip_marker(other, "r1").unwrap(), other);
        assert_eq!(
            strip_marker("<p>x<ac:inline-comment-marker ac:ref=\"r1\"/>y</p>", "r1").unwrap(),
            "<p>xy</p>"
        );
    }
}
