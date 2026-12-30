use alloc::string::String;
use core::fmt;

/// Error raised for malformed input, forbidden constructs, or values that
/// cannot be represented in StoreString syntax.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreStringError {
    message: String,
    offset: Option<usize>,
}

impl StoreStringError {
    pub fn new(message: impl Into<String>, offset: Option<usize>) -> Self {
        StoreStringError {
            message: message.into(),
            offset,
        }
    }

    pub(crate) fn at(message: impl Into<String>, offset: usize) -> Self {
        StoreStringError::new(message, Some(offset))
    }

    /// Replaces the source offset, used to translate offsets from a
    /// detached chunk body back into offsets within the chunk stream.
    pub(crate) fn with_offset(mut self, offset: usize) -> Self {
        self.offset = Some(offset);
        self
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// Byte offset into the source input, when known. (The JavaScript and
    /// Dart implementations report UTF-16 code-unit offsets; for ASCII —
    /// the overwhelmingly common case — the values coincide.)
    pub fn offset(&self) -> Option<usize> {
        self.offset
    }
}

impl fmt::Display for StoreStringError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.offset {
            Some(offset) => write!(f, "{} (at offset {})", self.message, offset),
            None => write!(f, "{}", self.message),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for StoreStringError {}

/// Result alias with [`StoreStringError`] failures.
pub type Result<T> = core::result::Result<T, StoreStringError>;
