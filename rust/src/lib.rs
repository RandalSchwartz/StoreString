#![doc = include_str!("../README.md")]
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

#[cfg(feature = "std")]
extern crate std;

use alloc::{format, vec::Vec};

mod chunks;
mod error;
mod lexer;
mod parser;
mod stringify;
mod value;

pub use chunks::{parse_chunks_with_options, stringify_chunks};
pub use error::{Result, StoreStringError};
pub use stringify::stringify;
pub use value::{StoreChunk, StoreRecord, Value};

use lexer::Lexer;
use parser::Parser;

/// Options controlling parsing and resource limits (SPEC section 7).
///
/// Start from [`ParseOptions::default()`] and override fields directly or
/// with the `with_*` builders; struct-update syntax
/// (`..ParseOptions::default()`) also works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseOptions {
    /// Maximum structural nesting depth of constructed values (default 64).
    pub max_depth: usize,
    /// Maximum total number of elements/nodes constructed across the whole
    /// parse (for chunk streams, across all frames). Default 1,000,000.
    pub max_elements: usize,
    /// Maximum input size in bytes. Default 16 MiB.
    pub max_input_bytes: usize,
}

impl Default for ParseOptions {
    fn default() -> Self {
        ParseOptions {
            max_depth: 64,
            max_elements: 1_000_000,
            max_input_bytes: 16 * 1024 * 1024,
        }
    }
}

impl ParseOptions {
    pub fn with_max_depth(mut self, max_depth: usize) -> Self {
        self.max_depth = max_depth;
        self
    }

    pub fn with_max_elements(mut self, max_elements: usize) -> Self {
        self.max_elements = max_elements;
        self
    }

    pub fn with_max_input_bytes(mut self, max_input_bytes: usize) -> Self {
        self.max_input_bytes = max_input_bytes;
        self
    }
}

/// Parses a single Safe StoreString expression.
///
/// # Example
///
/// ```
/// use storestring::{parse, Value};
///
/// assert_eq!(
///     parse("#(1 2 nil)").unwrap(),
///     Value::Array(vec![Value::Int(1), Value::Int(2), Value::Nil])
/// );
/// ```
pub fn parse(input: &str) -> Result<Value> {
    parse_with_options(input, ParseOptions::default())
}

pub fn parse_with_options(input: &str, options: ParseOptions) -> Result<Value> {
    parse_with_shared_budget(input, options, &mut 0)
}

/// Parses with an element counter shared across calls (chunk streams), so
/// `max_elements` bounds the total work of the whole stream rather than
/// resetting per chunk.
pub(crate) fn parse_with_shared_budget(
    input: &str,
    options: ParseOptions,
    spent: &mut usize,
) -> Result<Value> {
    if input.len() > options.max_input_bytes {
        return Err(StoreStringError::at(
            format!(
                "Input length {} exceeds maximum (max_input_bytes = {})",
                input.len(),
                options.max_input_bytes
            ),
            0,
        ));
    }
    let mut parser = Parser::new(Lexer::new(input), options, *spent)?;
    let value = parser.parse_document()?;
    *spent = parser.elements();
    Ok(value)
}

/// Parses a `!`-delimited chunk stream (fileout framing).
///
/// Complete frames are returned in order. A trailing chunk without its
/// terminating `!` (EOF mid-write) is a truncation error, as is a dangling
/// header chunk with no following payload.
pub fn parse_chunks(input: &str) -> Result<Vec<StoreChunk>> {
    parse_chunks_with_options(input, ParseOptions::default())
}
