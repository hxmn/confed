//! A deliberately lenient XHTML-fragment parser.
//!
//! Confluence storage format is *not* a well-formed XML document: it is a
//! fragment with no root element, it uses the `ac:` / `ri:` namespace prefixes
//! without ever declaring them, and it happily contains HTML entities
//! (`&nbsp;`, `&mdash;`) that no DTD in the payload defines. A strict parser
//! rejects all of that, so we run `quick-xml` in its most forgiving mode and do
//! entity handling ourselves.
//!
//! Every node keeps the exact byte range it occupies in the source. Those spans
//! are the foundation of the whole "only regenerate what changed" guarantee:
//! a block we do not touch is re-emitted as `&storage[span.0..span.1]`.

use quick_xml::events::Event;
use quick_xml::Reader;

use crate::error::{ConvertError, ConvertResult};

#[derive(Clone, Debug)]
pub enum Node {
    Element(Element),
    /// Character data exactly as it appeared in the source (still escaped).
    Text(Chars),
    /// `<![CDATA[ ... ]]>`; `raw` is the *inner* text, `span` covers the markers.
    CData(Chars),
    Comment(Chars),
    /// Processing instructions, doctypes, XML declarations: kept verbatim.
    Raw(Chars),
    /// An element nested deeper than [`MAX_DEPTH`], kept as its source bytes
    /// with nothing parsed inside it. Everything that walks the tree recurses,
    /// so a page nested ten thousand levels deep would overflow the stack —
    /// including freeing the tree. A block holding one is preserved verbatim.
    Deep(Chars),
}

/// How deep elements nest before the rest of a subtree is kept unparsed. Far
/// beyond any page a person writes — a layout, a macro, a table and a dozen
/// list levels together come to about twenty — and well within the stack of
/// any thread confed converts on.
pub const MAX_DEPTH: usize = 100;

impl Node {
    pub fn span(&self) -> (usize, usize) {
        match self {
            Node::Element(e) => e.span,
            Node::Text(c) | Node::CData(c) | Node::Comment(c) | Node::Raw(c) | Node::Deep(c) => {
                c.span
            }
        }
    }

    pub fn as_element(&self) -> Option<&Element> {
        match self {
            Node::Element(e) => Some(e),
            _ => None,
        }
    }

    /// True when this node carries no visible content (whitespace-only text,
    /// comments). Used to decide whether a top-level node is a real block.
    pub fn is_blank(&self) -> bool {
        match self {
            Node::Text(c) => unescape(&c.raw).trim().is_empty(),
            Node::CData(c) => c.raw.trim().is_empty(),
            _ => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Chars {
    pub span: (usize, usize),
    pub raw: String,
}

#[derive(Clone, Debug)]
pub struct Element {
    /// Qualified name as written, e.g. `ac:structured-macro`.
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
    pub span: (usize, usize),
}

impl Element {
    /// Name without its namespace prefix.
    pub fn local(&self) -> &str {
        match self.name.split_once(':') {
            Some((_, local)) => local,
            None => &self.name,
        }
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// Attribute lookup ignoring the namespace prefix (`ac:name` matches `name`).
    pub fn attr_local(&self, local: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == local || k.split_once(':').map(|(_, l)| l) == Some(local))
            .map(|(_, v)| v.as_str())
    }

    pub fn child_elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(Node::as_element)
    }

    pub fn child_local(&self, local: &str) -> Option<&Element> {
        self.child_elements().find(|e| e.local() == local)
    }

    /// Concatenated, unescaped text of the whole subtree.
    pub fn text(&self) -> String {
        let mut out = String::new();
        collect_text(&self.children, &mut out);
        out
    }
}

fn collect_text(nodes: &[Node], out: &mut String) {
    for n in nodes {
        match n {
            Node::Text(c) => out.push_str(&unescape(&c.raw)),
            Node::CData(c) => out.push_str(&c.raw),
            Node::Element(e) => collect_text(&e.children, out),
            _ => {}
        }
    }
}

/// HTML void elements: storage format is *usually* XHTML (`<br/>`), but pages
/// imported from elsewhere contain bare `<br>`. Treat them as self-closing so a
/// stray one cannot swallow the rest of the document.
///
/// Only unprefixed names count — `<ac:link>` is a container that happens to be
/// spelled like the HTML void element `<link>`.
pub fn is_void(qname: &str) -> bool {
    !qname.contains(':')
        && matches!(
            qname,
            "br" | "hr" | "img" | "col" | "input" | "meta" | "link" | "area" | "base" | "wbr"
        )
}

/// Parse a storage fragment into a node forest with exact byte spans.
///
/// This never fails on undeclared entities or namespace prefixes; the only way
/// it errors is a truly unreadable byte stream.
pub fn parse_fragment(src: &str) -> ConvertResult<Vec<Node>> {
    let mut reader = Reader::from_str(src);
    {
        let cfg = reader.config_mut();
        cfg.check_end_names = false;
        cfg.allow_unmatched_ends = true;
        cfg.allow_dangling_amp = true;
        cfg.check_comments = false;
        cfg.expand_empty_elements = false;
        cfg.trim_text(false);
    }

    let mut stack: Vec<Element> = Vec::new();
    let mut roots: Vec<Node> = Vec::new();

    loop {
        let start = reader.buffer_position() as usize;
        let event = reader
            .read_event()
            .map_err(|e| ConvertError::Parse(format!("byte {start}: {e}")))?;
        let end = reader.buffer_position() as usize;

        match event {
            Event::Eof => break,
            Event::Start(e) if stack.len() >= MAX_DEPTH && !is_void(e.name().as_ref()) => {
                let end = skip_subtree(&mut reader, src.len());
                let chars = Chars {
                    span: (start, end),
                    raw: src[start..end].to_string(),
                };
                push(&mut stack, &mut roots, Node::Deep(chars));
            }
            Event::Start(e) => {
                let name = e.name().as_ref().to_owned();
                let attrs = decode_attrs(&e);
                let el = Element {
                    name,
                    attrs,
                    children: Vec::new(),
                    span: (start, end),
                };
                if is_void(&el.name) {
                    push(&mut stack, &mut roots, Node::Element(el));
                } else {
                    stack.push(el);
                }
            }
            Event::Empty(e) => {
                let name = e.name().as_ref().to_owned();
                let attrs = decode_attrs(&e);
                let el = Element {
                    name,
                    attrs,
                    children: Vec::new(),
                    span: (start, end),
                };
                push(&mut stack, &mut roots, Node::Element(el));
            }
            Event::End(e) => {
                let name = e.name().as_ref().to_owned();
                match stack.iter().rposition(|el| el.name == name) {
                    Some(idx) => {
                        // Auto-close anything left open inside it.
                        while stack.len() > idx + 1 {
                            let mut inner = stack.pop().expect("len > idx + 1");
                            inner.span.1 = start;
                            push(&mut stack, &mut roots, Node::Element(inner));
                        }
                        let mut el = stack.pop().expect("rposition found it");
                        el.span.1 = end;
                        push(&mut stack, &mut roots, Node::Element(el));
                    }
                    // A close tag with nothing open: keep the bytes as text so
                    // spans still reconstruct the document.
                    None => push(
                        &mut stack,
                        &mut roots,
                        Node::Text(Chars {
                            span: (start, end),
                            raw: src[start..end].to_string(),
                        }),
                    ),
                }
            }
            Event::Text(_) | Event::GeneralRef(_) => {
                let chars = Chars {
                    span: (start, end),
                    raw: src[start..end].to_string(),
                };
                push_text(&mut stack, &mut roots, chars);
            }
            Event::CData(_) => {
                let inner = src[start..end]
                    .strip_prefix("<![CDATA[")
                    .and_then(|s| s.strip_suffix("]]>"))
                    .unwrap_or("")
                    .to_string();
                push(
                    &mut stack,
                    &mut roots,
                    Node::CData(Chars {
                        span: (start, end),
                        raw: inner,
                    }),
                );
            }
            Event::Comment(_) => {
                let raw = src[start..end].to_string();
                push(
                    &mut stack,
                    &mut roots,
                    Node::Comment(Chars {
                        span: (start, end),
                        raw,
                    }),
                );
            }
            _ => {
                let raw = src[start..end].to_string();
                push(
                    &mut stack,
                    &mut roots,
                    Node::Raw(Chars {
                        span: (start, end),
                        raw,
                    }),
                );
            }
        }
    }

    // Unclosed elements run to the end of the fragment.
    while let Some(mut el) = stack.pop() {
        el.span.1 = src.len();
        push(&mut stack, &mut roots, Node::Element(el));
    }

    Ok(roots)
}

/// Read past the rest of an element whose start tag was just read, without
/// building anything: where it ends, by counting starts and ends. One that
/// never closes runs to the end of the fragment, as an unclosed element does.
fn skip_subtree(reader: &mut Reader<&[u8]>, len: usize) -> usize {
    let mut depth = 1usize;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) if !is_void(e.name().as_ref()) => {
                depth += 1;
            }
            Ok(Event::End(e)) if !is_void(e.name().as_ref()) => {
                depth -= 1;
                if depth == 0 {
                    return reader.buffer_position() as usize;
                }
            }
            Ok(Event::Eof) | Err(_) => return len,
            Ok(_) => {}
        }
    }
}

/// Whether any element under `el` was too deep to parse.
pub fn contains_deep(el: &Element) -> bool {
    // A stack, not recursion: this is the check that keeps recursion safe.
    let mut pending: Vec<&Element> = vec![el];
    while let Some(next) = pending.pop() {
        for child in &next.children {
            match child {
                Node::Deep(_) => return true,
                Node::Element(inner) => pending.push(inner),
                _ => {}
            }
        }
    }
    false
}

fn push(stack: &mut [Element], roots: &mut Vec<Node>, node: Node) {
    match stack.last_mut() {
        Some(parent) => parent.children.push(node),
        None => roots.push(node),
    }
}

/// Text and entity-reference events arrive separately; stitch adjacent ones back
/// into a single node so callers see one run of characters.
fn push_text(stack: &mut [Element], roots: &mut Vec<Node>, chars: Chars) {
    let siblings = match stack.last_mut() {
        Some(parent) => &mut parent.children,
        None => &mut *roots,
    };
    if let Some(Node::Text(prev)) = siblings.last_mut() {
        if prev.span.1 == chars.span.0 {
            prev.span.1 = chars.span.1;
            prev.raw.push_str(&chars.raw);
            return;
        }
    }
    siblings.push(Node::Text(chars));
}

fn decode_attrs(e: &quick_xml::events::BytesStart<'_>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut attrs = e.attributes();
    attrs.with_checks(false);
    for a in attrs.flatten() {
        let key = a.key.as_ref().to_owned();
        let value = unescape(&a.value);
        out.push((key, value));
    }
    out
}

// ---------------------------------------------------------------------------
// Entities
// ---------------------------------------------------------------------------

/// Named entities Confluence emits that XML does not define: every HTML 4
/// entity, plus the HTML5 names for invisible and spacing characters. Each
/// expands to its character — `&zwnj;`, `&shy;` and `&lrm;` included, which
/// are invisible but are content. Anything not in here (and not numeric) is
/// left literal rather than treated as an error — losing an `&` is worse
/// than showing one.
///
/// The one exception is `&nbsp;`, which becomes a plain space: a
/// non-breaking space is invisible in Markdown and trips up every diff and
/// hash we compute.
pub(crate) const NAMED_ENTITIES: &[(&str, &str)] = &[
    ("Aacute", "\u{c1}"),
    ("aacute", "\u{e1}"),
    ("Acirc", "\u{c2}"),
    ("acirc", "\u{e2}"),
    ("acute", "\u{b4}"),
    ("AElig", "\u{c6}"),
    ("aelig", "\u{e6}"),
    ("af", "\u{2061}"),
    ("Agrave", "\u{c0}"),
    ("agrave", "\u{e0}"),
    ("alefsym", "\u{2135}"),
    ("Alpha", "\u{391}"),
    ("alpha", "\u{3b1}"),
    ("amp", "&"),
    ("and", "\u{2227}"),
    ("ang", "\u{2220}"),
    ("apos", "'"),
    ("ApplyFunction", "\u{2061}"),
    ("Aring", "\u{c5}"),
    ("aring", "\u{e5}"),
    ("asymp", "\u{2248}"),
    ("Atilde", "\u{c3}"),
    ("atilde", "\u{e3}"),
    ("Auml", "\u{c4}"),
    ("auml", "\u{e4}"),
    ("bdquo", "\u{201e}"),
    ("Beta", "\u{392}"),
    ("beta", "\u{3b2}"),
    ("brvbar", "\u{a6}"),
    ("bull", "\u{2022}"),
    ("cap", "\u{2229}"),
    ("Ccedil", "\u{c7}"),
    ("ccedil", "\u{e7}"),
    ("cedil", "\u{b8}"),
    ("cent", "\u{a2}"),
    ("check", "\u{2713}"),
    ("Chi", "\u{3a7}"),
    ("chi", "\u{3c7}"),
    ("circ", "\u{2c6}"),
    ("clubs", "\u{2663}"),
    ("cong", "\u{2245}"),
    ("copy", "\u{a9}"),
    ("crarr", "\u{21b5}"),
    ("cross", "\u{2717}"),
    ("cup", "\u{222a}"),
    ("curren", "\u{a4}"),
    ("Dagger", "\u{2021}"),
    ("dagger", "\u{2020}"),
    ("dArr", "\u{21d3}"),
    ("darr", "\u{2193}"),
    ("dash", "\u{2010}"),
    ("deg", "\u{b0}"),
    ("Delta", "\u{394}"),
    ("delta", "\u{3b4}"),
    ("diams", "\u{2666}"),
    ("divide", "\u{f7}"),
    ("Eacute", "\u{c9}"),
    ("eacute", "\u{e9}"),
    ("Ecirc", "\u{ca}"),
    ("ecirc", "\u{ea}"),
    ("Egrave", "\u{c8}"),
    ("egrave", "\u{e8}"),
    ("empty", "\u{2205}"),
    ("emsp", "\u{2003}"),
    ("emsp13", "\u{2004}"),
    ("emsp14", "\u{2005}"),
    ("ensp", "\u{2002}"),
    ("Epsilon", "\u{395}"),
    ("epsilon", "\u{3b5}"),
    ("equiv", "\u{2261}"),
    ("Eta", "\u{397}"),
    ("eta", "\u{3b7}"),
    ("ETH", "\u{d0}"),
    ("eth", "\u{f0}"),
    ("Euml", "\u{cb}"),
    ("euml", "\u{eb}"),
    ("euro", "\u{20ac}"),
    ("exist", "\u{2203}"),
    ("fnof", "\u{192}"),
    ("forall", "\u{2200}"),
    ("frac12", "\u{bd}"),
    ("frac14", "\u{bc}"),
    ("frac34", "\u{be}"),
    ("frasl", "\u{2044}"),
    ("Gamma", "\u{393}"),
    ("gamma", "\u{3b3}"),
    ("ge", "\u{2265}"),
    ("gt", ">"),
    ("hairsp", "\u{200a}"),
    ("hArr", "\u{21d4}"),
    ("harr", "\u{2194}"),
    ("hearts", "\u{2665}"),
    ("hellip", "\u{2026}"),
    ("horbar", "\u{2015}"),
    ("hyphen", "\u{2010}"),
    ("Iacute", "\u{cd}"),
    ("iacute", "\u{ed}"),
    ("ic", "\u{2063}"),
    ("Icirc", "\u{ce}"),
    ("icirc", "\u{ee}"),
    ("iexcl", "\u{a1}"),
    ("Igrave", "\u{cc}"),
    ("igrave", "\u{ec}"),
    ("image", "\u{2111}"),
    ("infin", "\u{221e}"),
    ("int", "\u{222b}"),
    ("InvisibleComma", "\u{2063}"),
    ("InvisibleTimes", "\u{2062}"),
    ("Iota", "\u{399}"),
    ("iota", "\u{3b9}"),
    ("iquest", "\u{bf}"),
    ("isin", "\u{2208}"),
    ("it", "\u{2062}"),
    ("Iuml", "\u{cf}"),
    ("iuml", "\u{ef}"),
    ("Kappa", "\u{39a}"),
    ("kappa", "\u{3ba}"),
    ("Lambda", "\u{39b}"),
    ("lambda", "\u{3bb}"),
    ("lang", "\u{2329}"),
    ("laquo", "\u{ab}"),
    ("lArr", "\u{21d0}"),
    ("larr", "\u{2190}"),
    ("lceil", "\u{2308}"),
    ("ldquo", "\u{201c}"),
    ("le", "\u{2264}"),
    ("lfloor", "\u{230a}"),
    ("lowast", "\u{2217}"),
    ("loz", "\u{25ca}"),
    ("lrm", "\u{200e}"),
    ("lsaquo", "\u{2039}"),
    ("lsquo", "\u{2018}"),
    ("lt", "<"),
    ("macr", "\u{af}"),
    ("mdash", "\u{2014}"),
    ("MediumSpace", "\u{205f}"),
    ("micro", "\u{b5}"),
    ("middot", "\u{b7}"),
    ("minus", "\u{2212}"),
    ("Mu", "\u{39c}"),
    ("mu", "\u{3bc}"),
    ("nabla", "\u{2207}"),
    ("nbsp", " "),
    ("ndash", "\u{2013}"),
    ("ne", "\u{2260}"),
    ("NegativeMediumSpace", "\u{200b}"),
    ("NegativeThickSpace", "\u{200b}"),
    ("NegativeThinSpace", "\u{200b}"),
    ("NegativeVeryThinSpace", "\u{200b}"),
    ("ni", "\u{220b}"),
    ("NoBreak", "\u{2060}"),
    ("NonBreakingSpace", " "),
    ("not", "\u{ac}"),
    ("notin", "\u{2209}"),
    ("nsub", "\u{2284}"),
    ("Ntilde", "\u{d1}"),
    ("ntilde", "\u{f1}"),
    ("Nu", "\u{39d}"),
    ("nu", "\u{3bd}"),
    ("numsp", "\u{2007}"),
    ("Oacute", "\u{d3}"),
    ("oacute", "\u{f3}"),
    ("Ocirc", "\u{d4}"),
    ("ocirc", "\u{f4}"),
    ("OElig", "\u{152}"),
    ("oelig", "\u{153}"),
    ("Ograve", "\u{d2}"),
    ("ograve", "\u{f2}"),
    ("oline", "\u{203e}"),
    ("Omega", "\u{3a9}"),
    ("omega", "\u{3c9}"),
    ("Omicron", "\u{39f}"),
    ("omicron", "\u{3bf}"),
    ("oplus", "\u{2295}"),
    ("or", "\u{2228}"),
    ("ordf", "\u{aa}"),
    ("ordm", "\u{ba}"),
    ("Oslash", "\u{d8}"),
    ("oslash", "\u{f8}"),
    ("Otilde", "\u{d5}"),
    ("otilde", "\u{f5}"),
    ("otimes", "\u{2297}"),
    ("Ouml", "\u{d6}"),
    ("ouml", "\u{f6}"),
    ("para", "\u{b6}"),
    ("part", "\u{2202}"),
    ("permil", "\u{2030}"),
    ("perp", "\u{22a5}"),
    ("Phi", "\u{3a6}"),
    ("phi", "\u{3c6}"),
    ("Pi", "\u{3a0}"),
    ("pi", "\u{3c0}"),
    ("piv", "\u{3d6}"),
    ("plusmn", "\u{b1}"),
    ("pound", "\u{a3}"),
    ("Prime", "\u{2033}"),
    ("prime", "\u{2032}"),
    ("prod", "\u{220f}"),
    ("prop", "\u{221d}"),
    ("Psi", "\u{3a8}"),
    ("psi", "\u{3c8}"),
    ("puncsp", "\u{2008}"),
    ("quot", "\""),
    ("radic", "\u{221a}"),
    ("rang", "\u{232a}"),
    ("raquo", "\u{bb}"),
    ("rArr", "\u{21d2}"),
    ("rarr", "\u{2192}"),
    ("rceil", "\u{2309}"),
    ("rdquo", "\u{201d}"),
    ("real", "\u{211c}"),
    ("reg", "\u{ae}"),
    ("rfloor", "\u{230b}"),
    ("Rho", "\u{3a1}"),
    ("rho", "\u{3c1}"),
    ("rlm", "\u{200f}"),
    ("rsaquo", "\u{203a}"),
    ("rsquo", "\u{2019}"),
    ("sbquo", "\u{201a}"),
    ("Scaron", "\u{160}"),
    ("scaron", "\u{161}"),
    ("sdot", "\u{22c5}"),
    ("sect", "\u{a7}"),
    ("shy", "\u{ad}"),
    ("Sigma", "\u{3a3}"),
    ("sigma", "\u{3c3}"),
    ("sigmaf", "\u{3c2}"),
    ("sim", "\u{223c}"),
    ("spades", "\u{2660}"),
    ("star", "\u{2605}"),
    ("sub", "\u{2282}"),
    ("sube", "\u{2286}"),
    ("sum", "\u{2211}"),
    ("sup", "\u{2283}"),
    ("sup1", "\u{b9}"),
    ("sup2", "\u{b2}"),
    ("sup3", "\u{b3}"),
    ("supe", "\u{2287}"),
    ("szlig", "\u{df}"),
    ("Tau", "\u{3a4}"),
    ("tau", "\u{3c4}"),
    ("there4", "\u{2234}"),
    ("Theta", "\u{398}"),
    ("theta", "\u{3b8}"),
    ("thetasym", "\u{3d1}"),
    ("thinsp", "\u{2009}"),
    ("ThinSpace", "\u{2009}"),
    ("THORN", "\u{de}"),
    ("thorn", "\u{fe}"),
    ("tilde", "\u{2dc}"),
    ("times", "\u{d7}"),
    ("trade", "\u{2122}"),
    ("Uacute", "\u{da}"),
    ("uacute", "\u{fa}"),
    ("uArr", "\u{21d1}"),
    ("uarr", "\u{2191}"),
    ("Ucirc", "\u{db}"),
    ("ucirc", "\u{fb}"),
    ("Ugrave", "\u{d9}"),
    ("ugrave", "\u{f9}"),
    ("uml", "\u{a8}"),
    ("upsih", "\u{3d2}"),
    ("Upsilon", "\u{3a5}"),
    ("upsilon", "\u{3c5}"),
    ("Uuml", "\u{dc}"),
    ("uuml", "\u{fc}"),
    ("VeryThinSpace", "\u{200a}"),
    ("weierp", "\u{2118}"),
    ("Xi", "\u{39e}"),
    ("xi", "\u{3be}"),
    ("Yacute", "\u{dd}"),
    ("yacute", "\u{fd}"),
    ("yen", "\u{a5}"),
    ("Yuml", "\u{178}"),
    ("yuml", "\u{ff}"),
    ("ZeroWidthSpace", "\u{200b}"),
    ("Zeta", "\u{396}"),
    ("zeta", "\u{3b6}"),
    ("zwj", "\u{200d}"),
    ("zwnj", "\u{200c}"),
];

/// Lenient XML/HTML entity expansion. Unknown references survive untouched.
pub fn unescape(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'&' {
            let ch_len = char_len(bytes[i]);
            out.push_str(&input[i..i + ch_len]);
            i += ch_len;
            continue;
        }
        // Longest entity name is `NegativeVeryThinSpace`; cap the scan so a lone `&`
        // in prose does not cost a linear search of the rest of the document.
        // Scanning bytes (not chars) is safe because an entity name is ASCII —
        // a multi-byte character just ends the scan.
        let limit = (i + 32).min(bytes.len());
        let semi = (i + 1..limit).find(|&j| bytes[j] == b';');
        match semi {
            Some(j) => {
                let name = std::str::from_utf8(&bytes[i + 1..j]).unwrap_or("");
                match expand_entity(name) {
                    Some(text) => {
                        out.push_str(&text);
                        i = j + 1;
                    }
                    None => {
                        out.push('&');
                        i += 1;
                    }
                }
            }
            None => {
                out.push('&');
                i += 1;
            }
        }
    }
    out
}

fn char_len(first: u8) -> usize {
    match first {
        0x00..=0x7f => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        _ => 4,
    }
}

fn expand_entity(name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    if let Some(digits) = name.strip_prefix('#') {
        let code = match digits
            .strip_prefix('x')
            .or_else(|| digits.strip_prefix('X'))
        {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => digits.parse::<u32>().ok()?,
        };
        return char::from_u32(code).map(|c| c.to_string());
    }
    NAMED_ENTITIES
        .iter()
        .find(|(k, _)| *k == name)
        .map(|(_, v)| (*v).to_string())
}

/// Escape text for insertion into storage-format character data.
pub fn escape_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

/// Escape text for insertion into a storage-format attribute value.
pub fn escape_attr(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// Well-formedness gate for anything we are about to hand to Confluence.
///
/// Strict about tag balance (that is the failure mode that corrupts a page),
/// deliberately permissive about undeclared prefixes and entities (storage
/// format is full of both and they are not errors on the server).
pub fn check_well_formed(fragment: &str) -> Result<(), String> {
    let mut reader = Reader::from_str(fragment);
    {
        let cfg = reader.config_mut();
        // The names are matched here rather than by the reader, which knows
        // nothing of void elements: a bare `<br>` would leave it waiting for a
        // `</br>` and refuse the `</p>` that really closes the paragraph — the
        // same input [`parse_fragment`] reads without complaint.
        cfg.check_end_names = false;
        cfg.allow_unmatched_ends = true;
        cfg.allow_dangling_amp = true;
        cfg.check_comments = false;
        cfg.expand_empty_elements = false;
        cfg.trim_text(false);
    }
    let mut open: Vec<(String, u64)> = Vec::new();
    loop {
        let pos = reader.buffer_position();
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                let name = e.name().as_ref().to_owned();
                if !is_void(&name) {
                    open.push((name, pos));
                }
            }
            Ok(Event::End(e)) => {
                let name = e.name().as_ref().to_owned();
                // `</br>` closes nothing: browsers read it as another break.
                if is_void(&name) {
                    continue;
                }
                match open.pop() {
                    Some((expected, _)) if expected == name => {}
                    Some((expected, at)) => {
                        return Err(format!(
                            "byte {pos}: </{name}> closes <{expected}>, opened at byte {at}"
                        ))
                    }
                    None => return Err(format!("unexpected closing tag </{name}> at byte {pos}")),
                }
            }
            Ok(_) => {}
            Err(e) => return Err(format!("byte {pos}: {e}")),
        }
    }
    match open.as_slice() {
        [] => Ok(()),
        [(name, at)] => Err(format!("<{name}> at byte {at} is never closed")),
        [(name, at), rest @ ..] => Err(format!(
            "<{name}> at byte {at} and {} more element(s) are never closed",
            rest.len()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans_reconstruct(src: &str) {
        let nodes = parse_fragment(src).unwrap();
        let mut cursor = 0usize;
        let mut rebuilt = String::new();
        for n in &nodes {
            let (s, e) = n.span();
            assert!(s >= cursor, "span {s}..{e} goes backwards in {src:?}");
            rebuilt.push_str(&src[cursor..s]);
            rebuilt.push_str(&src[s..e]);
            cursor = e;
        }
        rebuilt.push_str(&src[cursor..]);
        assert_eq!(rebuilt, src, "spans do not reconstruct {src:?}");
    }

    #[test]
    fn spans_are_exact() {
        for src in [
            "<p>hello</p>",
            "  <p>a</p>\n<p>b</p>  ",
            "<p>a &nbsp; b &mdash; c</p>",
            "<ac:structured-macro ac:name=\"code\"><ac:plain-text-body><![CDATA[x]]></ac:plain-text-body></ac:structured-macro>",
            "text at top level",
            "<hr/><p>after</p>",
            "<!-- a comment --><p>x</p>",
            "<p>unclosed",
            "</stray><p>ok</p>",
            "<br><p>void start tag</p>",
        ] {
            spans_reconstruct(src);
        }
    }

    #[test]
    fn undeclared_prefixes_and_entities_parse() {
        let src = "<ac:layout><ri:thing ri:x=\"1\"/>&nbsp;&unknown;</ac:layout>";
        let nodes = parse_fragment(src).unwrap();
        assert_eq!(nodes.len(), 1);
        let el = nodes[0].as_element().unwrap();
        assert_eq!(el.name, "ac:layout");
        assert_eq!(el.text(), " &unknown;");
    }

    #[test]
    fn attributes_keep_prefixes_and_unescape() {
        let nodes = parse_fragment(r#"<ri:attachment ri:filename="a &amp; b.png"/>"#).unwrap();
        let el = nodes[0].as_element().unwrap();
        assert_eq!(el.attr("ri:filename"), Some("a & b.png"));
        assert_eq!(el.attr_local("filename"), Some("a & b.png"));
    }

    #[test]
    fn cdata_inner_text_excludes_markers() {
        let nodes = parse_fragment("<x><![CDATA[a ]] b]]></x>").unwrap();
        let el = nodes[0].as_element().unwrap();
        assert_eq!(el.text(), "a ]] b");
    }

    #[test]
    fn unescape_is_lenient() {
        assert_eq!(unescape("a &amp; b"), "a & b");
        assert_eq!(unescape("&nbsp;x&nbsp;"), " x ");
        assert_eq!(unescape("&#65;&#x42;"), "AB");
        assert_eq!(unescape("50 &percnt; done"), "50 &percnt; done");
        assert_eq!(unescape("R&D and Q&A"), "R&D and Q&A");
        assert_eq!(unescape("&mdash;"), "\u{2014}");
        assert_eq!(unescape("no entities here"), "no entities here");
    }

    /// The entity scan looks ahead a fixed number of *bytes*; a multi-byte
    /// character landing inside that window must not be sliced through.
    #[test]
    fn unescape_never_splits_a_multibyte_character() {
        assert_eq!(unescape("Q1 &ndash; Q2 – done"), "Q1 \u{2013} Q2 – done");
        assert_eq!(unescape("R&D – 支払い"), "R&D – 支払い");
        assert_eq!(unescape("&👍;"), "&👍;");
        assert_eq!(unescape("a&b–c&d"), "a&b–c&d");
    }

    #[test]
    fn well_formedness_check() {
        assert!(check_well_formed("<p>ok</p>").is_ok());
        assert!(check_well_formed("<p>a &nbsp; b</p>").is_ok());
        assert!(check_well_formed("<ac:x ac:y=\"1\"><ri:z/></ac:x>").is_ok());
        assert!(check_well_formed("<p>oops").is_err());
        assert!(check_well_formed("<p>oops</div>").is_err());
        assert!(check_well_formed("</p>").is_err());
    }

    /// Storage imported from elsewhere carries HTML's bare void elements. The
    /// parser reads them, so the gate must too — or no edit to the page,
    /// however far from the `<br>`, could ever be pushed.
    #[test]
    fn bare_void_elements_are_well_formed() {
        assert!(check_well_formed("<p>one<br>two</p>").is_ok());
        assert!(check_well_formed("<p>one<br>two<br></br>three</p>").is_ok());
        assert!(check_well_formed("<table><tr><td>a<br>b</td></tr></table>").is_ok());
        assert!(check_well_formed("<p><img src=\"x.png\">caption</p>").is_ok());
        // Still strict about everything that is not void.
        assert!(check_well_formed("<p><strong>a<br></p>").is_err());
        assert!(
            check_well_formed("<ac:link>x").is_err(),
            "prefixed names are never void"
        );
    }

    #[test]
    fn adjacent_text_and_entities_merge() {
        let nodes = parse_fragment("a &amp; b").unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].span(), (0, 9));
    }
}
