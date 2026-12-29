//! The block map ties storage byte ranges to the Markdown lines they produced.
//! It is what makes "only regenerate what changed" possible on push.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    Paragraph,
    Heading,
    List,
    TaskList,
    Table,
    Code,
    Admonition,
    Image,
    Quote,
    Rule,
    Expand,
    /// An element confed does not model: kept verbatim in a `confluence` fence.
    Preserved,
    Other,
}

impl BlockKind {
    /// Blocks whose Markdown must never be re-parsed into storage — they carry
    /// raw storage bytes and are copied through untouched.
    pub fn is_verbatim(self) -> bool {
        matches!(self, BlockKind::Preserved)
    }
}

/// One top-level block: its bytes in the storage document and its lines in the
/// rendered Markdown.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BlockEntry {
    pub kind: BlockKind,
    /// Byte range in the storage body: `storage[start..end]` is this block.
    pub storage_span: (usize, usize),
    /// Line range in the Markdown body, 0-based and half-open: `[start, end)`.
    pub md_span: (usize, usize),
    /// sha256 of the Markdown text of this block, used to align base vs. local.
    pub hash: String,
}

impl BlockEntry {
    pub fn md_line_count(&self) -> usize {
        self.md_span.1.saturating_sub(self.md_span.0)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BlockMap {
    pub blocks: Vec<BlockEntry>,
}

/// Which of a block's two spans: bytes of storage, or lines of Markdown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Storage,
    Markdown,
}

impl std::fmt::Display for Side {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Side::Storage => "storage",
            Side::Markdown => "Markdown",
        })
    }
}

/// How a block map fails to describe the body it is checked against.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SpanError {
    #[error("block {block}: inverted {side} span {}..{}", span.0, span.1)]
    Inverted {
        block: usize,
        side: Side,
        span: (usize, usize),
    },
    #[error("block {block}: storage span {}..{} exceeds body length {len}", span.0, span.1)]
    PastEnd {
        block: usize,
        span: (usize, usize),
        len: usize,
    },
    #[error("block {block}: storage span {}..{} falls inside a character", span.0, span.1)]
    InsideCharacter { block: usize, span: (usize, usize) },
    #[error("block {block}: {side} span {}..{} overlaps the previous block", span.0, span.1)]
    Overlapping {
        block: usize,
        side: Side,
        span: (usize, usize),
    },
}

impl BlockMap {
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    /// Storage spans must cover the document in order without overlapping,
    /// and start and end on character boundaries: a map recorded against
    /// another body can point into the middle of a Cyrillic letter, and
    /// slicing there would panic rather than fall back.
    pub fn validate_spans(&self, storage: &str) -> Result<(), SpanError> {
        let mut prev_end = 0usize;
        for (block, b) in self.blocks.iter().enumerate() {
            let (start, end) = b.storage_span;
            let span = (start, end);
            if start > end {
                return Err(SpanError::Inverted {
                    block,
                    side: Side::Storage,
                    span,
                });
            }
            if end > storage.len() {
                return Err(SpanError::PastEnd {
                    block,
                    span,
                    len: storage.len(),
                });
            }
            if !storage.is_char_boundary(start) || !storage.is_char_boundary(end) {
                return Err(SpanError::InsideCharacter { block, span });
            }
            if start < prev_end {
                return Err(SpanError::Overlapping {
                    block,
                    side: Side::Storage,
                    span,
                });
            }
            prev_end = end;
        }
        Ok(())
    }

    /// Markdown line ranges must be ordered and non-overlapping.
    pub fn validate_md_spans(&self) -> Result<(), SpanError> {
        let mut prev_end = 0usize;
        for (block, b) in self.blocks.iter().enumerate() {
            let (start, end) = b.md_span;
            let span = (start, end);
            if start > end {
                return Err(SpanError::Inverted {
                    block,
                    side: Side::Markdown,
                    span,
                });
            }
            if start < prev_end {
                return Err(SpanError::Overlapping {
                    block,
                    side: Side::Markdown,
                    span,
                });
            }
            prev_end = end;
        }
        Ok(())
    }

    /// The Markdown text of a block, given the full Markdown body.
    pub fn block_markdown(&self, index: usize, markdown: &str) -> Option<String> {
        let entry = self.blocks.get(index)?;
        Some(slice_lines(markdown, entry.md_span.0, entry.md_span.1))
    }
}

/// Extract `[start, end)` lines from `text`, keeping a trailing newline when the
/// original had one.
pub fn slice_lines(text: &str, start: usize, end: usize) -> String {
    let mut out = String::new();
    for (i, line) in text.split_inclusive('\n').enumerate() {
        if i >= end {
            break;
        }
        if i >= start {
            out.push_str(line);
        }
    }
    out
}

pub fn hash_text(text: &str) -> String {
    // Inline comment marks are a layer over the content, never content: a
    // block whose only difference is a mark must hash the same, or an untouched
    // paragraph would be regenerated because somebody commented on it.
    let text = if text.contains("<!--") {
        crate::marks::strip(text).body
    } else {
        text.to_string()
    };
    // A table's column padding is layout, not content: one cell that renders
    // wider re-pads every row, and that must not make the table — or, through
    // a stale block map, the whole page — look changed.
    let text = if text.trim_start().starts_with('|') {
        text.lines()
            .map(normalize_table_line)
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        text
    };
    hash_raw(&text)
}

/// [`hash_text`] as it was before table padding was normalized: what block
/// maps recorded by an older confed hold.
pub(crate) fn hash_text_unpadded_legacy(text: &str) -> String {
    let text = if text.contains("<!--") {
        crate::marks::strip(text).body
    } else {
        text.to_string()
    };
    hash_raw(&text)
}

fn hash_raw(text: &str) -> String {
    let mut hasher = Sha256::new();
    // Normalize trailing whitespace so cosmetic edits do not look like content
    // changes and force a needless block regeneration.
    hasher.update(text.trim_end().as_bytes());
    hex(&hasher.finalize())
}

/// Lowercase hex, the form the hashes have always been stored in.
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// `text` with the padding of its table rows taken out (see
/// [`normalize_table_line`]); every other line as it is.
pub fn normalize_table_padding(text: &str) -> String {
    if !text.lines().any(|l| l.trim_start().starts_with('|')) {
        return text.to_string();
    }
    let mut out: String = text
        .lines()
        .map(normalize_table_line)
        .collect::<Vec<_>>()
        .join("\n");
    if text.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// A table row with its padding taken out: runs of whitespace become one
/// space, and in the delimiter row runs of `-` become one.
fn normalize_table_line(line: &str) -> String {
    let trimmed = line.trim();
    if !trimmed.starts_with('|') {
        return line.to_string();
    }
    let collapsed = trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed
        .chars()
        .all(|c| matches!(c, '|' | '-' | ':' | ' '))
    {
        let mut out = String::with_capacity(collapsed.len());
        for c in collapsed.chars().filter(|c| *c != ' ') {
            if !(c == '-' && out.ends_with('-')) {
                out.push(c);
            }
        }
        return out;
    }
    collapsed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: BlockKind, s: (usize, usize), m: (usize, usize)) -> BlockEntry {
        BlockEntry {
            kind,
            storage_span: s,
            md_span: m,
            hash: hash_text("x"),
        }
    }

    #[test]
    fn valid_maps_pass_validation() {
        let map = BlockMap {
            blocks: vec![
                entry(BlockKind::Paragraph, (0, 10), (0, 2)),
                entry(BlockKind::Heading, (10, 25), (2, 4)),
            ],
        };
        map.validate_spans(&"x".repeat(25)).unwrap();
        map.validate_md_spans().unwrap();
    }

    #[test]
    fn overlapping_storage_spans_are_rejected() {
        let map = BlockMap {
            blocks: vec![
                entry(BlockKind::Paragraph, (0, 10), (0, 2)),
                entry(BlockKind::Paragraph, (5, 20), (2, 4)),
            ],
        };
        assert!(map.validate_spans(&"x".repeat(20)).is_err());
    }

    #[test]
    fn spans_past_the_end_are_rejected() {
        let map = BlockMap {
            blocks: vec![entry(BlockKind::Paragraph, (0, 99), (0, 1))],
        };
        assert!(map.validate_spans(&"x".repeat(10)).is_err());
    }

    #[test]
    fn spans_inside_a_character_are_rejected() {
        // "Фраза" is two bytes a letter: 3 is the middle of the second one.
        let map = BlockMap {
            blocks: vec![entry(BlockKind::Paragraph, (0, 3), (0, 1))],
        };
        assert_eq!(
            map.validate_spans("Фраза"),
            Err(SpanError::InsideCharacter {
                block: 0,
                span: (0, 3)
            })
        );
        let map = BlockMap {
            blocks: vec![entry(BlockKind::Paragraph, (0, 4), (0, 1))],
        };
        assert!(map.validate_spans("Фраза").is_ok());
    }

    #[test]
    fn line_slicing_is_half_open() {
        let md = "a\nb\nc\n";
        assert_eq!(slice_lines(md, 0, 1), "a\n");
        assert_eq!(slice_lines(md, 1, 3), "b\nc\n");
        assert_eq!(slice_lines(md, 2, 9), "c\n");
    }

    #[test]
    fn hashing_is_blind_to_inline_comment_marks() {
        assert_eq!(
            hash_text("a <!--c 1 note-->b<!--/c 1--> c"),
            hash_text("a b c")
        );
        assert_ne!(hash_text("a <!-- other -->b c"), hash_text("a b c"));
    }

    #[test]
    fn hashing_ignores_trailing_whitespace_only() {
        assert_eq!(hash_text("hello\n\n"), hash_text("hello"));
        assert_eq!(
            hash_text("| A   | Long header |\n|-----|-------------|\n| 1   | x           |\n"),
            hash_text("| A | Long header |\n| --- | --- |\n| 1 | x |\n"),
            "padding is not content"
        );
        assert_ne!(
            hash_text("| A | B |\n|---|---|\n| 1 | x |"),
            hash_text("| A | B |\n|---|---|\n| 1 | y |")
        );
        assert_ne!(hash_text("hello"), hash_text("Hello"));
        assert_ne!(hash_text("a\nb"), hash_text("a b"));
    }
}
