use alloc::{
    borrow::ToOwned,
    format,
    string::{String, ToString},
    vec::Vec,
};

use crate::error::{Result, StoreStringError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BinOp {
    Arrow,
    At,
}

impl BinOp {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            BinOp::Arrow => "->",
            BinOp::At => "@",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TokKind {
    Int(i64),
    Float(f64),
    Str(String),
    Char(char),
    Symbol(String),
    Bytes(Vec<u8>),
    Ident(String),
    Keyword(String),
    BinOp(BinOp),
    LParen,
    RParen,
    HashLParen,
    Semi,
    Eof,
}

#[derive(Debug, Clone)]
pub(crate) struct Token {
    pub(crate) kind: TokKind,
    pub(crate) pos: usize,
}

impl Token {
    pub(crate) fn label(&self) -> String {
        match &self.kind {
            TokKind::Int(v) => v.to_string(),
            TokKind::Float(v) => format!("{v:?}"),
            TokKind::Str(v) | TokKind::Ident(v) | TokKind::Keyword(v) | TokKind::Symbol(v) => {
                v.clone()
            }
            TokKind::Char(c) => c.to_string(),
            TokKind::Bytes(_) => "#[...]".to_string(),
            TokKind::BinOp(op) => op.as_str().to_string(),
            TokKind::LParen => "(".to_string(),
            TokKind::RParen => ")".to_string(),
            TokKind::HashLParen => "#(".to_string(),
            TokKind::Semi => ";".to_string(),
            TokKind::Eof => "EOF".to_string(),
        }
    }
}

pub(crate) fn is_ws_byte(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

pub(crate) fn trim_ws(s: &str) -> &str {
    s.trim_matches(|c| matches!(c, ' ' | '\t' | '\r' | '\n'))
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_part(b: u8) -> bool {
    is_ident_start(b) || b.is_ascii_digit()
}

pub(crate) fn is_valid_ident(s: &str) -> bool {
    let mut bytes = s.bytes();
    match bytes.next() {
        Some(first) if is_ident_start(first) => bytes.all(is_ident_part),
        _ => false,
    }
}

/// Matches `^(?:[A-Za-z_][A-Za-z0-9_]*|(?:[A-Za-z_][A-Za-z0-9_]*:)+)$`.
pub(crate) fn is_valid_ident_symbol(s: &str) -> bool {
    if !s.contains(':') {
        return is_valid_ident(s);
    }
    if !s.ends_with(':') {
        return false;
    }
    s[..s.len() - 1].split(':').all(is_valid_ident)
}

/// Matches `^(?:with:){1,4}$`.
pub(crate) fn is_with_selector(s: &str) -> bool {
    let mut count = 0usize;
    let mut rest = s;
    while let Some(stripped) = rest.strip_prefix("with:") {
        count += 1;
        rest = stripped;
    }
    (1..=4).contains(&count) && rest.is_empty()
}

/// Splits a keyword selector like `at:put:` into `["at", "put"]`.
pub(crate) fn selector_keys(selector: &str) -> Vec<&str> {
    let body = selector.strip_suffix(':').unwrap_or(selector);
    body.split(':').collect()
}

/// Scans a single-quoted literal starting at the opening `'`.
/// `what` is used in the unterminated-literal error message.
fn scan_quoted(src: &str, pos: &mut usize, what: &str, start: usize) -> Result<String> {
    let bytes = src.as_bytes();
    *pos += 1; // opening '
    let content_start = *pos;
    // Scan for the closing `'` first (byte-wise is exact: `'` is
    // ASCII and cannot occur inside a multi-byte UTF-8 sequence),
    // recording whether any `''` escape occurs. Without escapes
    // the value is one exact-size slice copy; with escapes, bulk
    // segment copies into a pre-sized String (capacity is an upper
    // bound, over-reserving by one byte per escape).
    let mut scan = content_start;
    let mut has_escape = false;
    let content_end = loop {
        match bytes[scan..].iter().position(|&b| b == b'\'') {
            None => {
                return Err(StoreStringError::at(format!("Unterminated {what}"), start));
            }
            Some(rel) => {
                let p = scan + rel;
                if bytes.get(p + 1) == Some(&b'\'') {
                    has_escape = true;
                    scan = p + 2;
                    continue;
                }
                break p;
            }
        }
    };
    *pos = content_end + 1;
    if !has_escape {
        return Ok(src[content_start..content_end].to_owned());
    }
    let mut out = String::with_capacity(content_end - content_start);
    let mut seg_start = content_start;
    let mut p = content_start;
    while p < content_end {
        if bytes[p] == b'\'' {
            out.push_str(&src[seg_start..p]);
            out.push('\'');
            p += 2;
            seg_start = p;
        } else {
            p += 1;
        }
    }
    out.push_str(&src[seg_start..content_end]);
    Ok(out)
}

fn int_out_of_range(start: usize) -> StoreStringError {
    StoreStringError::at("Integer literal out of range", start)
}

/// Converts an accumulated magnitude to a signed `i64`, rejecting
/// magnitudes past the sign-dependent limit (`2^63` for negative,
/// `i64::MAX` otherwise). Accumulation in `u64` is exact for this
/// check: leading zeros never overflow, every value fitting `i64`
/// fits `u64`, and overflow past `u64` during accumulation is
/// certainly out of range — the same accept/reject semantics as
/// an `i128` intermediate, without `i128` arithmetic.
fn int_from_magnitude(neg: bool, magnitude: u64, start: usize) -> Result<i64> {
    let limit: u64 = if neg {
        9_223_372_036_854_775_808
    } else {
        9_223_372_036_854_775_807
    };
    if magnitude > limit {
        return Err(int_out_of_range(start));
    }
    // magnitude <= 2^63 here; the cast + wrapping_neg maps the
    // 2^63 magnitude to i64::MIN correctly.
    Ok(if neg {
        (magnitude as i64).wrapping_neg()
    } else {
        magnitude as i64
    })
}

/// Streaming lexer: produces one token at a time as the parser pulls
/// them, instead of materializing an eager `Vec<Token>` for the whole
/// input. Resource bounds therefore come from the parser's own budgets
/// (`max_depth`, `max_elements`, and the `max_input_bytes` check done
/// before lexing) rather than a heuristic token-count cap — which both
/// avoids token-vector allocation proportional to the input when a
/// small element budget is in force, and cannot falsely reject valid
/// inputs whose tokens-per-element ratio exceeds an assumed constant
/// (parenthesized elements, large `#[...]` byte arrays, or grouping
/// parentheses under a large `max_depth`).
pub(crate) struct Lexer<'a> {
    src: &'a str,
    bytes: &'a [u8],
    i: usize,
    done: bool,
}

impl<'a> Lexer<'a> {
    pub(crate) fn new(src: &'a str) -> Self {
        Lexer {
            src,
            bytes: src.as_bytes(),
            i: 0,
            done: false,
        }
    }

    pub(crate) fn next_token(&mut self) -> Result<Token> {
        if self.done {
            return Ok(Token {
                kind: TokKind::Eof,
                pos: self.src.len(),
            });
        }
        let bytes = self.bytes;
        let src = self.src;
        let n = bytes.len();

        loop {
            if self.i >= n {
                self.done = true;
                return Ok(Token {
                    kind: TokKind::Eof,
                    pos: n,
                });
            }
            let b = bytes[self.i];

            if is_ws_byte(b) {
                self.i += 1;
                continue;
            }

            // Smalltalk comment "..." ("" escapes a literal quote).
            if b == b'"' {
                let start = self.i;
                self.i += 1;
                let mut closed = false;
                while self.i < n {
                    if bytes[self.i] == b'"' {
                        if bytes.get(self.i + 1) == Some(&b'"') {
                            self.i += 2;
                            continue;
                        }
                        self.i += 1;
                        closed = true;
                        break;
                    }
                    self.i += 1;
                }
                if !closed {
                    return Err(StoreStringError::at("Unterminated comment", start));
                }
                continue;
            }

            // Forbidden tokens (SPEC 2.4).
            if matches!(b, b'[' | b']' | b'^' | b'|' | b'{' | b'}') {
                return Err(StoreStringError::at(
                    format!("Forbidden token '{}'", b as char),
                    self.i,
                ));
            }
            if b == b':' && bytes.get(self.i + 1) == Some(&b'=') {
                return Err(StoreStringError::at("Forbidden assignment ':='", self.i));
            }

            // Punctuation.
            if b == b'(' {
                let tok = Token {
                    kind: TokKind::LParen,
                    pos: self.i,
                };
                self.i += 1;
                return Ok(tok);
            }
            if b == b')' {
                let tok = Token {
                    kind: TokKind::RParen,
                    pos: self.i,
                };
                self.i += 1;
                return Ok(tok);
            }
            if b == b';' {
                let tok = Token {
                    kind: TokKind::Semi,
                    pos: self.i,
                };
                self.i += 1;
                return Ok(tok);
            }

            // Binary operators -> and @.
            if b == b'-' && bytes.get(self.i + 1) == Some(&b'>') {
                let tok = Token {
                    kind: TokKind::BinOp(BinOp::Arrow),
                    pos: self.i,
                };
                self.i += 2;
                return Ok(tok);
            }
            if b == b'@' {
                let tok = Token {
                    kind: TokKind::BinOp(BinOp::At),
                    pos: self.i,
                };
                self.i += 1;
                return Ok(tok);
            }

            // Character literal $x (one Unicode scalar).
            if b == b'$' {
                let start = self.i;
                self.i += 1;
                let ch = src[self.i..]
                    .chars()
                    .next()
                    .ok_or_else(|| StoreStringError::at("Unterminated character literal", start))?;
                self.i += ch.len_utf8();
                return Ok(Token {
                    kind: TokKind::Char(ch),
                    pos: start,
                });
            }

            // String literal '...' ('' escapes a literal quote).
            if b == b'\'' {
                let start = self.i;
                let value = scan_quoted(src, &mut self.i, "string literal", start)?;
                return Ok(Token {
                    kind: TokKind::Str(value),
                    pos: start,
                });
            }

            // Hash: #(...) #[...] #'...' #ident
            if b == b'#' {
                let start = self.i;
                self.i += 1;
                match bytes.get(self.i).copied() {
                    Some(b'(') => {
                        self.i += 1;
                        return Ok(Token {
                            kind: TokKind::HashLParen,
                            pos: start,
                        });
                    }
                    Some(b'[') => {
                        self.i += 1;
                        let mut data: Vec<u8> = Vec::new();
                        let mut closed = false;
                        while self.i < n {
                            while self.i < n && is_ws_byte(bytes[self.i]) {
                                self.i += 1;
                            }
                            if self.i < n && bytes[self.i] == b']' {
                                self.i += 1;
                                closed = true;
                                break;
                            }
                            if self.i >= n {
                                break;
                            }
                            let num_start = self.i;
                            while self.i < n && bytes[self.i].is_ascii_digit() {
                                self.i += 1;
                            }
                            if self.i == num_start {
                                return Err(StoreStringError::at(
                                    "Expected byte integer in #[...]",
                                    self.i,
                                ));
                            }
                            let text = &src[num_start..self.i];
                            let v: u64 = text.parse().map_err(|_| {
                                StoreStringError::at(
                                    format!("Byte value {text} out of range 0..255"),
                                    num_start,
                                )
                            })?;
                            if v > 255 {
                                return Err(StoreStringError::at(
                                    format!("Byte value {v} out of range 0..255"),
                                    num_start,
                                ));
                            }
                            // No per-literal element charge: a byte array
                            // is one constructed node; its size is bounded
                            // by the input-length check performed before
                            // lexing (max_input_bytes).
                            data.push(v as u8);
                        }
                        if !closed {
                            return Err(StoreStringError::at(
                                "Unterminated ByteArray #[...]",
                                start,
                            ));
                        }
                        return Ok(Token {
                            kind: TokKind::Bytes(data),
                            pos: start,
                        });
                    }
                    Some(b'\'') => {
                        let value = scan_quoted(src, &mut self.i, "quoted symbol", start)?;
                        return Ok(Token {
                            kind: TokKind::Symbol(value),
                            pos: start,
                        });
                    }
                    Some(next) if is_ident_start(next) => {
                        let s = self.i;
                        while self.i < n && (is_ident_part(bytes[self.i]) || bytes[self.i] == b':')
                        {
                            self.i += 1;
                        }
                        let sym = &src[s..self.i];
                        if !is_valid_ident_symbol(sym) {
                            return Err(StoreStringError::at(
                                format!("Invalid symbol '#{sym}'"),
                                start,
                            ));
                        }
                        return Ok(Token {
                            kind: TokKind::Symbol(sym.to_owned()),
                            pos: start,
                        });
                    }
                    _ => {
                        return Err(StoreStringError::at("Invalid # literal", start));
                    }
                }
            }

            // Numbers: decimal int, radix int (16rFF), float.
            if b.is_ascii_digit()
                || (b == b'-'
                    && bytes
                        .get(self.i + 1)
                        .map(|next| next.is_ascii_digit())
                        .unwrap_or(false))
            {
                let start = self.i;
                let neg = b == b'-';
                if neg {
                    self.i += 1;
                }
                let d_start = self.i;
                while self.i < n && bytes[self.i].is_ascii_digit() {
                    self.i += 1;
                }

                if self.i < n && bytes[self.i] == b'r' {
                    let radix_text = &src[d_start..self.i];
                    let radix: u32 = radix_text.parse().map_err(|_| {
                        StoreStringError::at(format!("Invalid radix {radix_text}"), start)
                    })?;
                    if !(2..=36).contains(&radix) {
                        return Err(StoreStringError::at(
                            format!("Invalid radix {radix}"),
                            start,
                        ));
                    }
                    self.i += 1; // 'r'
                    let r_start = self.i;
                    while self.i < n && bytes[self.i].is_ascii_alphanumeric() {
                        self.i += 1;
                    }
                    if self.i == r_start {
                        return Err(StoreStringError::at("Missing radix digits", start));
                    }
                    let mut magnitude: u64 = 0;
                    for ch in src[r_start..self.i].chars() {
                        let digit = ch.to_digit(radix).ok_or_else(|| {
                            StoreStringError::at(
                                format!("Invalid digit '{ch}' for radix {radix}"),
                                start,
                            )
                        })?;
                        magnitude = magnitude
                            .checked_mul(u64::from(radix))
                            .and_then(|m| m.checked_add(u64::from(digit)))
                            .ok_or_else(|| int_out_of_range(start))?;
                    }
                    let value = int_from_magnitude(neg, magnitude, start)?;
                    return Ok(Token {
                        kind: TokKind::Int(value),
                        pos: start,
                    });
                }

                let mut is_float = false;
                if self.i < n
                    && bytes[self.i] == b'.'
                    && bytes
                        .get(self.i + 1)
                        .map(|next| next.is_ascii_digit())
                        .unwrap_or(false)
                {
                    is_float = true;
                    self.i += 1;
                    while self.i < n && bytes[self.i].is_ascii_digit() {
                        self.i += 1;
                    }
                }
                if self.i < n && matches!(bytes[self.i], b'e' | b'E') {
                    is_float = true;
                    self.i += 1;
                    if self.i < n && matches!(bytes[self.i], b'+' | b'-') {
                        self.i += 1;
                    }
                    let e_start = self.i;
                    while self.i < n && bytes[self.i].is_ascii_digit() {
                        self.i += 1;
                    }
                    if self.i == e_start {
                        return Err(StoreStringError::at("Invalid float exponent", start));
                    }
                }
                let raw = &src[start..self.i];
                if is_float {
                    let value: f64 = raw
                        .parse()
                        .map_err(|_| StoreStringError::at("Invalid float literal", start))?;
                    return Ok(Token {
                        kind: TokKind::Float(value),
                        pos: start,
                    });
                }
                // Accumulate directly over the digit bytes (the
                // slice is digits only on this path) instead of
                // going through the generic str-radix parser.
                let mut magnitude: u64 = 0;
                for &b in &bytes[d_start..self.i] {
                    magnitude = magnitude
                        .checked_mul(10)
                        .and_then(|m| m.checked_add(u64::from(b - b'0')))
                        .ok_or_else(|| int_out_of_range(start))?;
                }
                let value = int_from_magnitude(neg, magnitude, start)?;
                return Ok(Token {
                    kind: TokKind::Int(value),
                    pos: start,
                });
            }

            // Identifiers and keywords.
            if is_ident_start(b) {
                let start = self.i;
                while self.i < n && is_ident_part(bytes[self.i]) {
                    self.i += 1;
                }
                if self.i < n && bytes[self.i] == b':' && bytes.get(self.i + 1) != Some(&b'=') {
                    // `_:` (in any selector segment, e.g. `_:a:` / `a:_:`) is
                    // the forbidden standalone `_` assignment operator, not a
                    // record field name: `stringify` rejects a `"_"` field, so
                    // parsing must reject it here with a source offset. Longer
                    // words containing underscores (`a_:`, `_a:`) are fine.
                    if &src[start..self.i] == "_" {
                        return Err(StoreStringError::at("Forbidden assignment '_'", start));
                    }
                    self.i += 1;
                    return Ok(Token {
                        kind: TokKind::Keyword(src[start..self.i].to_owned()),
                        pos: start,
                    });
                }
                let word = &src[start..self.i];
                if word == "_" {
                    return Err(StoreStringError::at("Forbidden assignment '_'", start));
                }
                return Ok(Token {
                    kind: TokKind::Ident(word.to_owned()),
                    pos: start,
                });
            }

            let ch = src[self.i..].chars().next().unwrap_or(b as char);
            return Err(StoreStringError::at(
                format!("Unexpected character '{ch}'"),
                self.i,
            ));
        }
    }
}
