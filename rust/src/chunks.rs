use alloc::{
    borrow::{Cow, ToOwned},
    format,
    string::String,
    vec::Vec,
};

use crate::error::{Result, StoreStringError};
use crate::lexer::{is_ws_byte, trim_ws};
use crate::stringify::stringify_value;
use crate::value::{StoreChunk, Value};
use crate::{parse_with_shared_budget, ParseOptions};

pub fn parse_chunks_with_options(input: &str, options: ParseOptions) -> Result<Vec<StoreChunk>> {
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
    let bytes = input.as_bytes();
    let n = bytes.len();
    let mut i = 0usize;
    let mut frames: Vec<StoreChunk> = Vec::new();
    let mut pending_header: Option<Value> = None;
    let mut pending_header_start: Option<usize> = None;
    // One element budget for the whole stream: every chunk body (header
    // or payload) charges against it, plus one per completed frame, so
    // a long stream cannot reset the counter per chunk.
    let mut spent_elements: usize = 0;

    while i < n {
        while i < n && is_ws_byte(bytes[i]) {
            i += 1;
        }
        if i >= n {
            break;
        }
        if bytes[i] == b'!' {
            let chunk_start = i;
            i += 1;
            // An empty terminator chunk (like "! !" at the end of a
            // fileout section) has only whitespace or EOF following.
            let mut j = i;
            while j < n && is_ws_byte(bytes[j]) {
                j += 1;
            }
            if j >= n {
                // A trailing `!` + whitespace is the fileout empty-chunk
                // terminator, but only directly after a completed payload.
                // At stream start (frames empty) or with a header still
                // pending it means the write was cut off mid-chunk.
                if frames.is_empty() || pending_header.is_some() {
                    return Err(StoreStringError::at(
                        "Truncated chunk: missing terminating !",
                        chunk_start,
                    ));
                }
                break;
            }
            let header_body = read_chunk_body(input, &mut i)?;
            let header_text = trim_ws(&header_body.text);
            if header_text.is_empty() {
                if pending_header.is_some() {
                    return Err(StoreStringError::at(
                        "Dangling header chunk without payload",
                        pending_header_start.unwrap_or(chunk_start),
                    ));
                }
                continue;
            }
            if pending_header.is_some() {
                return Err(StoreStringError::at(
                    "Dangling header chunk without payload",
                    pending_header_start.unwrap_or(chunk_start),
                ));
            }
            pending_header = Some(parse_chunk_body(
                input,
                &header_body,
                options,
                &mut spent_elements,
            )?);
            pending_header_start = Some(chunk_start);
            continue;
        }
        let body_start = i;
        let body = read_chunk_body(input, &mut i)?;
        if trim_ws(&body.text).is_empty() {
            continue;
        }
        let value = parse_chunk_body(input, &body, options, &mut spent_elements)?;
        charge_frame(&mut spent_elements, options, body_start)?;
        frames.push(StoreChunk {
            header: pending_header.take(),
            value,
        });
        pending_header_start = None;
    }

    if pending_header.is_some() {
        return Err(StoreStringError::at(
            "Dangling header chunk without payload",
            pending_header_start.unwrap_or(i),
        ));
    }
    Ok(frames)
}

/// A chunk body after `!!` unescaping. Only the body's raw span in the
/// original stream input (`raw_start..end`) is retained besides the
/// unescaped text: error offsets are translated back lazily, on the
/// error path only (see `translate_chunk_offset`), so the happy path
/// allocates no per-byte offset map (previously one `usize` per input
/// byte — an 8x heap amplification on multi-megabyte chunks).
struct ChunkBody {
    text: String,
    raw_start: usize,
    end: usize,
}

fn read_chunk_body(input: &str, i: &mut usize) -> Result<ChunkBody> {
    let raw_start = *i;
    let bytes = input.as_bytes();
    // Scan for the terminating `!` first (byte-wise scan is exact:
    // `!` is ASCII and cannot occur inside a multi-byte UTF-8
    // sequence), recording whether any `!!` escape occurs. The
    // unescaped text is then built by bulk slice copies instead of
    // per-char pushes into a growing String.
    let mut scan = raw_start;
    let mut has_escape = false;
    let end = loop {
        match bytes[scan..].iter().position(|&b| b == b'!') {
            None => {
                *i = bytes.len();
                return Err(StoreStringError::at(
                    "Truncated chunk: missing terminating !",
                    *i,
                ));
            }
            Some(rel) => {
                let p = scan + rel;
                if bytes.get(p + 1) == Some(&b'!') {
                    has_escape = true;
                    scan = p + 2;
                    continue;
                }
                break p;
            }
        }
    };
    *i = end + 1;
    let text = if !has_escape {
        // Fast path (common case): one exact-size allocation.
        input[raw_start..end].to_owned()
    } else {
        // Unescaped length <= raw length, with equality only when
        // there are no escapes (excluded here), so this capacity is
        // an upper bound over-reserving by one byte per escape.
        let mut text = String::with_capacity(end - raw_start);
        let mut seg_start = raw_start;
        let mut p = raw_start;
        while p < end {
            if bytes[p] == b'!' {
                text.push_str(&input[seg_start..p]);
                text.push('!');
                p += 2;
                seg_start = p;
            } else {
                p += 1;
            }
        }
        text.push_str(&input[seg_start..end]);
        text
    };
    Ok(ChunkBody {
        text,
        raw_start,
        end,
    })
}

/// Maps a byte offset in the unescaped body text back to a byte offset
/// in the original stream input, by walking the raw span once
/// (advancing two raw bytes for each `!!` pair, one byte otherwise).
/// `!` is ASCII and cannot occur inside a multi-byte UTF-8 sequence,
/// so a byte-wise walk is exact. An offset at or past the end of the
/// unescaped text maps to `body.end`.
fn translate_chunk_offset(input: &str, body: &ChunkBody, unescaped_offset: usize) -> usize {
    let raw = &input[body.raw_start..body.end];
    let bytes = raw.as_bytes();
    let mut produced = 0usize;
    let mut pos = 0usize;
    while produced < unescaped_offset && pos < bytes.len() {
        if bytes[pos] == b'!' && bytes.get(pos + 1) == Some(&b'!') {
            pos += 2;
        } else {
            pos += 1;
        }
        produced += 1;
    }
    body.raw_start + pos
}

/// Parses a chunk body, translating any error offset from
/// body-relative coordinates back to stream-input coordinates.
/// The body is passed untrimmed: trimming trailing whitespace
/// would corrupt an expression ending in a whitespace character
/// literal (`$ `, `$\t`, `$\n`, `$\r` — the whitespace is the
/// payload, not separator), and the lexer skips leading/trailing
/// whitespace on its own. (Whitespace-only bodies never reach
/// here; callers skip them.)
fn parse_chunk_body(
    input: &str,
    body: &ChunkBody,
    options: ParseOptions,
    spent_elements: &mut usize,
) -> Result<Value> {
    parse_with_shared_budget(&body.text, options, spent_elements).map_err(|e| {
        let Some(offset) = e.offset() else {
            return e;
        };
        e.with_offset(translate_chunk_offset(input, body, offset))
    })
}

/// Charges one element per completed frame against the shared budget.
fn charge_frame(spent: &mut usize, options: ParseOptions, pos: usize) -> Result<()> {
    *spent = spent
        .checked_add(1)
        .ok_or_else(|| StoreStringError::at("Maximum element count exceeded", pos))?;
    if *spent > options.max_elements {
        return Err(StoreStringError::at(
            format!("Maximum element count ({}) exceeded", options.max_elements),
            pos,
        ));
    }
    Ok(())
}

/// Serializes frames into `!`-delimited chunk format, escaping every
/// literal `!` as `!!`.
pub fn stringify_chunks(chunks: &[StoreChunk]) -> Result<String> {
    // Rough per-frame reserve to avoid repeated growth reallocations
    // of the accumulated output; growth stays amortized if a frame
    // exceeds the estimate.
    let mut out = String::with_capacity(chunks.len().saturating_mul(32));
    for chunk in chunks {
        if let Some(header) = &chunk.header {
            out.push('!');
            out.push_str(&escape_chunk(&stringify_value(header)?));
            out.push_str("!\n");
        }
        out.push_str(&escape_chunk(&stringify_value(&chunk.value)?));
        out.push_str("!\n");
    }
    Ok(out)
}

fn escape_chunk(s: &str) -> Cow<'_, str> {
    // Avoid allocating a copy when there is nothing to escape (the
    // common case: most encoded values contain no `!`).
    if s.contains('!') {
        Cow::Owned(s.replace('!', "!!"))
    } else {
        Cow::Borrowed(s)
    }
}
