use thiserror::Error;

/// The result of a conversion.
pub type ConvertResult<T> = std::result::Result<T, ConvertError>;

/// Why a page could not be converted.
#[derive(Debug, Error)]
pub enum ConvertError {
    /// The storage format is not well-formed.
    #[error("could not parse storage format: {0}")]
    Parse(String),

    /// A ```` ```confluence ```` fence no longer contains well-formed XML. The push
    /// is refused rather than uploading a corrupted macro.
    #[error("preserved block at line {line} is not well-formed XML: {detail}")]
    InvalidPreservedBlock {
        /// The line the block starts on, from 1.
        line: usize,
        /// What is wrong with it.
        detail: String,
    },

    /// The storage format could not be written.
    #[error("could not generate storage format: {0}")]
    Generate(String),

    /// The stored block map does not line up with the base Markdown, so
    /// block-level patching is unsafe; the caller should fall back to a full
    /// regeneration and warn.
    #[error("block map is stale: {0}")]
    StaleBlockMap(String),
}
