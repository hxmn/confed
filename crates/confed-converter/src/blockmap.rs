use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// What a top-level storage block becomes in Markdown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    /// `p`, or loose text at the top level.
    Paragraph,
    /// `h1` to `h6`.
    Heading,
    /// `ul` or `ol`.
    List,
    /// `ac:task-list`: a list of checkboxes.
    TaskList,
    /// A table of plain cells, written as a GFM table.
    Table,
    /// A `code` or `noformat` macro: a fenced code block.
    Code,
    /// An `info`, `note`, `tip`, `warning` or `panel` macro: a GitHub alert.
    Admonition,
    /// A top-level `ac:image`.
    Image,
    /// `blockquote`.
    Quote,
    /// `hr`: a thematic break.
    Rule,
    /// An `expand` macro: a `<details>` element.
    Expand,
    /// An element confed does not model: kept verbatim in a `confluence` fence.
    Preserved,
    /// A `toc` macro, written as a marker comment.
    Other,
}

impl BlockKind {
    /// Whether the block's Markdown is raw storage, copied through and never re-parsed.
    #[must_use]
    pub fn is_verbatim(self) -> bool {
        matches!(self, BlockKind::Preserved)
    }
}

/// One top-level block: its bytes in the storage body and its lines in the rendered
/// Markdown.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BlockEntry {
    /// What the block became.
    pub kind: BlockKind,
    /// Byte range in the storage body: `storage[start..end]` is this block.
    pub storage_span: (usize, usize),
    /// Line range in the Markdown body, 0-based and half-open: `[start, end)`.
    pub md_span: (usize, usize),
    /// Hex sha256 of the block's Markdown without its layout, for telling an edited block.
    pub hash: String,
}

impl BlockEntry {
    /// How many Markdown lines the block takes, its trailing blank line included.
    #[must_use]
    pub fn md_line_count(&self) -> usize {
        self.md_span.1.saturating_sub(self.md_span.0)
    }
}

/// Ties the storage bytes of every top-level block to the Markdown lines they
/// produced. Stored beside the page, so a push regenerates only what changed.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BlockMap {
    /// In document order. Blocks that render to nothing are left out.
    pub blocks: Vec<BlockEntry>,
}

/// Which of a block's two spans: bytes of storage, or lines of Markdown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Byte offsets in the storage body.
    Storage,
    /// Line numbers in the Markdown.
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
    /// A span that ends before it starts.
    #[error("block {block}: inverted {side} span {}..{}", span.0, span.1)]
    Inverted {
        /// Index of the block in the map.
        block: usize,
        /// Which of its spans.
        side: Side,
        /// The span, as `(start, end)`.
        span: (usize, usize),
    },
    /// A storage span that runs past the end of the body.
    #[error("block {block}: storage span {}..{} exceeds body length {len}", span.0, span.1)]
    PastEnd {
        /// Index of the block in the map.
        block: usize,
        /// The span, as `(start, end)`.
        span: (usize, usize),
        /// Length of the body in bytes.
        len: usize,
    },
    /// A storage span with an edge in the middle of a multi-byte character.
    #[error("block {block}: storage span {}..{} falls inside a character", span.0, span.1)]
    InsideCharacter {
        /// Index of the block in the map.
        block: usize,
        /// The span, as `(start, end)`.
        span: (usize, usize),
    },
    /// A span that starts before the one before it ends.
    #[error("block {block}: {side} span {}..{} overlaps the previous block", span.0, span.1)]
    Overlapping {
        /// Index of the later block in the map.
        block: usize,
        /// Which of its spans.
        side: Side,
        /// The span, as `(start, end)`.
        span: (usize, usize),
    },
}

impl BlockMap {
    /// Whether the page has no blocks, though it may still have storage bytes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// How many top-level blocks there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    /// Check that the storage spans can be cut out of `storage`: in order, not
    /// overlapping, inside it and on character boundaries.
    ///
    /// # Errors
    ///
    /// The first span that breaks one of these, as when the map was recorded against
    /// another body.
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

    /// Check that the Markdown line ranges are in order and do not overlap.
    ///
    /// # Errors
    ///
    /// The first range that is inverted or overlaps the one before it.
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

    /// The Markdown of the block at `index`, given the whole body; `None` past the last block.
    #[must_use]
    pub fn block_markdown(&self, index: usize, markdown: &str) -> Option<String> {
        let entry = self.blocks.get(index)?;
        Some(slice_lines(markdown, entry.md_span.0, entry.md_span.1))
    }
}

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
    // A comment on a paragraph must not make it look edited (ADR-0021#d4)
    let text = if text.contains("<!--") {
        crate::marks::strip(text).body
    } else {
        text.to_string()
    };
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
    hasher.update(text.trim_end().as_bytes());
    hex(&hasher.finalize())
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// `text` with the padding of its table rows taken out, for comparing Markdown whose
/// columns were only re-aligned.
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
