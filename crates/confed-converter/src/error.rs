use thiserror::Error;

/// Result of a conversion.
pub type ConvertResult<T> = std::result::Result<T, ConvertError>;

/// Why a body could not be converted.
#[derive(Debug, Error)]
pub enum ConvertError {
    /// The storage body cannot be read as markup; says where and why.
    #[error("could not parse storage format: {0}")]
    Parse(String),

    /// A ```` ```confluence ```` fence no longer holds well-formed XML; nothing is uploaded.
    #[error("preserved block at line {line} is not well-formed XML: {detail}")]
    InvalidPreservedBlock {
        /// 1-based line of the fence's opener in the Markdown.
        line: usize,
        /// What the XML check found.
        detail: String,
    },

    /// The Markdown cannot be written as storage Confluence would accept.
    #[error("could not generate storage format: {0}")]
    Generate(String),

    /// The stored block map does not describe the base Markdown, so patching by block
    /// is unsafe: regenerate the whole body and warn.
    #[error("block map is stale: {0}")]
    StaleBlockMap(String),
}
