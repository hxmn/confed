//! Pages convert to Markdown and back.

mod deep;
mod generated;
mod golden;
mod property;
mod roundtrip;

use confed_converter::BlockEntry;

/// The Markdown of one block: its lines from `md_span`, as the block map
/// counts them.
fn block_text(markdown: &str, block: &BlockEntry) -> String {
    let (start, end) = block.md_span;
    markdown
        .split_inclusive('\n')
        .skip(start)
        .take(end.saturating_sub(start))
        .collect()
}
