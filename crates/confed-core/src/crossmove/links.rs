use std::collections::HashMap;

/// How the links in one page are read and what they should become.
pub struct LinkContext<'a> {
    /// The space a link that names none meant before the move: the page's own.
    pub space_before: &'a str,
    /// The page's space after the move.
    pub space_after: &'a str,
    /// Old `(space, title)` → new `(space, title)`.
    pub moves: &'a HashMap<(String, String), (String, String)>,
    /// Drop `ri:space-key` from a link that ends up naming the page's own space, rather than
    /// write that space's key.
    pub relativize: bool,
    /// Whether a page exists. With it, a link is changed only when the page it meant exists and
    /// the link does not reach it already. Without it, links are judged by how they are written
    /// alone.
    pub exists: Option<&'a PageExists<'a>>,
}

/// Whether a page with this space key and title exists.
pub type PageExists<'a> = dyn Fn(&str, &str) -> bool + 'a;

/// One link by title: what it reaches as written, and what it should.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkTarget {
    /// `(space, title)` the link resolves to as written, from the page's space after the move.
    pub reaches: (String, String),
    /// `(space, title)` of the page it meant, where that page is now.
    pub meant: (String, String),
    /// `(space, title)` it named before the move.
    pub named: (String, String),
}

/// Every link by title in `storage`, in order, resolved as [`rewrite_links`] sees it.
#[must_use]
pub fn link_targets(storage: &str, ctx: &LinkContext<'_>) -> Vec<LinkTarget> {
    let mut out = Vec::new();
    let mut rest = storage;
    while let Some((_, tail)) = split_at_tag(rest) {
        let Some((tag, after)) = split_after_tag(tail) else {
            break;
        };
        if let Some((target, _)) = resolve_tag(tag, ctx) {
            out.push(target);
        }
        rest = after;
    }
    out
}

// A link that names no space means the page's own (SPEC-0004#s10)
pub(super) fn resolve_tag(
    tag: &str,
    ctx: &LinkContext<'_>,
) -> Option<(LinkTarget, Option<String>)> {
    let attrs = attributes(tag);
    let title_attr = attrs.iter().find(|a| a.name == "ri:content-title")?;
    let named_space = attrs
        .iter()
        .find(|a| a.name == "ri:space-key")
        .map(|a| unescape(&a.value));
    let title = unescape(&title_attr.value);
    let before = named_space
        .clone()
        .unwrap_or_else(|| ctx.space_before.to_string());
    let named = (before, title.clone());
    let meant = ctx
        .moves
        .get(&named)
        .cloned()
        .unwrap_or_else(|| named.clone());
    let reaches = (
        named_space
            .clone()
            .unwrap_or_else(|| ctx.space_after.to_string()),
        title,
    );
    Some((
        LinkTarget {
            reaches,
            meant,
            named,
        },
        named_space,
    ))
}

/// Rewrites the `ri:page` links in `storage` so each still names the page it named before the
/// move. Returns the new storage and how many links changed.
///
/// Only `ri:space-key` and `ri:content-title` are touched, and only on links that would
/// otherwise reach the wrong page or none; every other byte stays. A link by id
/// (`ri:content-id`) survives a move as it is.
#[must_use]
pub fn rewrite_links(storage: &str, ctx: &LinkContext<'_>) -> (String, usize) {
    let mut out = String::with_capacity(storage.len());
    let mut changed = 0;
    let mut rest = storage;
    while let Some((before, tail)) = split_at_tag(rest) {
        out.push_str(before);
        let Some((tag, after)) = split_after_tag(tail) else {
            out.push_str(tail);
            return (out, changed);
        };
        match rewrite_tag(tag, ctx) {
            Some(new) => {
                changed += 1;
                out.push_str(&new);
            }
            None => out.push_str(tag),
        }
        rest = after;
    }
    out.push_str(rest);
    (out, changed)
}

pub(super) const PAGE_TAG: &str = "<ri:page";

fn split_at_tag(text: &str) -> Option<(&str, &str)> {
    text.split_at_checked(find_page_tag(text)?)
}

fn split_after_tag(text: &str) -> Option<(&str, &str)> {
    text.split_at_checked(tag_end(text)?)
}

// In CDATA and comments a tag is text, such as a code sample (SPEC-0004#s11)
pub(super) fn find_page_tag(text: &str) -> Option<usize> {
    const OPAQUE: [(&str, &str); 2] = [("<![CDATA[", "]]>"), ("<!--", "-->")];
    let mut offset = 0;
    loop {
        let at = offset + text.get(offset..)?.find(PAGE_TAG)?;
        let hidden = OPAQUE
            .iter()
            .filter_map(|(open, close)| {
                let start = offset + text.get(offset..at)?.find(open)?;
                Some((start, open.len(), close))
            })
            .min_by_key(|(start, ..)| *start);
        if let Some((start, open_len, close)) = hidden {
            let body = start + open_len;
            offset = body + text.get(body..)?.find(close)? + close.len();
            continue;
        }
        let next = text.get(at + PAGE_TAG.len()..)?.chars().next();
        if matches!(next, Some(c) if c.is_whitespace() || c == '/' || c == '>') {
            return Some(at);
        }
        offset = at + PAGE_TAG.len();
    }
}

pub(super) fn tag_end(text: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (i, c) in text.char_indices() {
        match quote {
            Some(open) => quote = quote.filter(|_| c != open),
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '>' => return Some(i + 1),
            None => {}
        }
    }
    None
}

pub(super) struct Attr {
    name: String,
    value: String,
    quote: char,
    span: std::ops::Range<usize>,
    value_span: std::ops::Range<usize>,
}

pub(super) fn attributes(tag: &str) -> Vec<Attr> {
    let mut attrs = Vec::new();
    let mut at = PAGE_TAG.len();
    while let Some(rest) = tag.get(at..).map(str::trim_start) {
        if rest.is_empty() || rest.starts_with(['/', '>']) {
            break;
        }
        let name_end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '=' | '/' | '>'))
            .unwrap_or(rest.len());
        let (name, rest) = rest.split_at(name_end);
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix('=').map(str::trim_start) else {
            at = tag.len() - rest.len();
            continue;
        };
        let Some(quote) = rest.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
            break;
        };
        let rest = rest.strip_prefix(quote).unwrap_or_default();
        let value = rest.split(quote).next().unwrap_or_default();
        let value_start = tag.len() - rest.len();
        let value_end = value_start + value.len();
        let end = (value_end + quote.len_utf8()).min(tag.len());
        attrs.push(Attr {
            name: name.to_string(),
            value: value.to_string(),
            quote,
            span: at..end,
            value_span: value_start..value_end,
        });
        at = end;
    }
    attrs
}

pub(super) fn rewrite_tag(tag: &str, ctx: &LinkContext<'_>) -> Option<String> {
    let attrs = attributes(tag);
    let title_attr = attrs.iter().find(|a| a.name == "ri:content-title")?;
    let space_attr = attrs.iter().find(|a| a.name == "ri:space-key");
    let title = unescape(&title_attr.value);
    let (link, named_space) = resolve_tag(tag, ctx)?;
    let (target_space, target_title) = link.meant.clone();

    // Rewriting a link to nothing would only move where it fails (ADR-0021#d112)
    if let Some(exists) = ctx.exists {
        if !exists(&target_space, &target_title) || link.reaches == link.meant {
            return None;
        }
    }

    let wanted_space: Option<String> = if target_space == ctx.space_after {
        match &named_space {
            Some(_) if ctx.relativize => None,
            Some(_) => Some(target_space),
            None => None,
        }
    } else {
        Some(target_space)
    };
    if wanted_space == named_space && target_title == title {
        return None;
    }

    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    if target_title != title {
        edits.push((
            title_attr.value_span.clone(),
            escape(&target_title, title_attr.quote),
        ));
    }
    match (space_attr, &wanted_space) {
        (Some(attr), Some(space)) if Some(space) != named_space.as_ref() => {
            edits.push((attr.value_span.clone(), escape(space, attr.quote)));
        }
        (Some(attr), None) => edits.push((attr.span.clone(), String::new())),
        (None, Some(space)) => {
            let at = PAGE_TAG.len();
            edits.push((at..at, format!(r#" ri:space-key="{}""#, escape(space, '"'))));
        }
        _ => {}
    }
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    let mut out = tag.to_string();
    for (range, text) in edits {
        out.replace_range(range, &text);
    }
    Some(out)
}

pub(super) fn escape(value: &str, quote: char) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if quote == '"' => out.push_str("&quot;"),
            '\'' if quote == '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

pub(super) fn unescape(value: &str) -> String {
    if !value.contains('&') {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some((before, tail)) = rest.split_once('&') {
        out.push_str(before);
        let Some((entity, after)) = tail.split_once(';') else {
            out.push('&');
            out.push_str(tail);
            return out;
        };
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => numeric_entity(entity),
        };
        if let Some(c) = decoded {
            out.push(c);
        } else {
            out.push('&');
            out.push_str(entity);
            out.push(';');
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

fn numeric_entity(entity: &str) -> Option<char> {
    let digits = entity.strip_prefix('#')?;
    let code = match digits.strip_prefix(['x', 'X']) {
        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
        None => digits.parse().ok()?,
    };
    char::from_u32(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn storage() -> impl Strategy<Value = String> {
        prop::collection::vec(
            prop_oneof![
                3 => "[a-zA-Z .]{0,8}",
                2 => Just(r#"<ac:link><ri:page ri:content-title="Onboarding" /></ac:link>"#.to_string()),
                1 => Just(r#"<ri:page ri:space-key="DOCS" ri:content-title="Onboarding"/>"#.to_string()),
                1 => Just(r"<ri:page ri:content-title='Team &amp; Handbook'>".to_string()),
                1 => Just("<![CDATA[<ri:page ri:content-title=\"Onboarding\" />]]>".to_string()),
                1 => Just("<!-- <ri:page ri:content-title=\"Onboarding\" /> -->".to_string()),
                1 => Just("<ri:page".to_string()),
                1 => Just("<![CDATA[".to_string()),
                1 => Just("&#x41;&bogus;&".to_string()),
                1 => "[<>\"'=/&;]{1,4}",
            ],
            0..10,
        )
        .prop_map(|parts| parts.concat())
    }

    fn rewrite(storage: &str) -> (String, usize) {
        let moves: HashMap<(String, String), (String, String)> = [(
            ("DOCS".to_string(), "Onboarding".to_string()),
            ("ENG".to_string(), "Onboarding".to_string()),
        )]
        .into();
        let ctx = LinkContext {
            space_before: "DOCS",
            space_after: "DOCS",
            moves: &moves,
            relativize: false,
            exists: None,
        };
        rewrite_links(storage, &ctx)
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 512, ..ProptestConfig::default() })]

        #[test]
        fn the_rewriter_is_total_and_idempotent(storage in storage()) {
            let (once, n) = rewrite(&storage);
            if n == 0 {
                prop_assert_eq!(&once, &storage);
            }
            let (twice, again) = rewrite(&once);
            prop_assert_eq!(again, 0, "a second pass changed {}:\n{}", again, once);
            prop_assert_eq!(twice, once);
        }
    }
}
