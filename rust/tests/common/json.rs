// ---------------------------------------------------------------------------
// Minimal JSON value + parser sufficient for the conformance corpus.
// (Keeps the test suite zero-dependency, like the crate itself.)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

impl PartialEq for Json {
    fn eq(&self, other: &Json) -> bool {
        match (self, other) {
            (Json::Null, Json::Null) => true,
            (Json::Bool(a), Json::Bool(b)) => a == b,
            (Json::Int(a), Json::Int(b)) => a == b,
            (Json::Float(a), Json::Float(b)) => a == b,
            (Json::Str(a), Json::Str(b)) => a == b,
            (Json::Array(a), Json::Array(b)) => a == b,
            (Json::Object(a), Json::Object(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .all(|(k, v)| b.iter().find(|(k2, _)| k2 == k).map(|(_, v2)| v2) == Some(v))
            }
            _ => false,
        }
    }
}

struct JsonParser {
    chars: Vec<char>,
    i: usize,
}

impl JsonParser {
    fn new(text: &str) -> Self {
        JsonParser {
            chars: text.chars().collect(),
            i: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.i).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.i += 1;
        }
    }

    fn expect(&mut self, c: char) {
        assert_eq!(self.peek(), Some(c), "expected {c:?} in JSON at {}", self.i);
        self.i += 1;
    }

    fn parse_value(&mut self) -> Json {
        self.skip_ws();
        match self.peek().expect("unexpected EOF in JSON") {
            '{' => self.parse_object(),
            '[' => self.parse_array(),
            '"' => Json::Str(self.parse_string()),
            't' => {
                self.consume_literal("true");
                Json::Bool(true)
            }
            'f' => {
                self.consume_literal("false");
                Json::Bool(false)
            }
            'n' => {
                self.consume_literal("null");
                Json::Null
            }
            _ => self.parse_number(),
        }
    }

    fn consume_literal(&mut self, lit: &str) {
        for expected in lit.chars() {
            assert_eq!(self.peek(), Some(expected), "invalid JSON literal");
            self.i += 1;
        }
    }

    fn parse_object(&mut self) -> Json {
        self.expect('{');
        let mut entries = Vec::new();
        self.skip_ws();
        if self.peek() == Some('}') {
            self.i += 1;
            return Json::Object(entries);
        }
        loop {
            self.skip_ws();
            let key = self.parse_string();
            self.skip_ws();
            self.expect(':');
            let value = self.parse_value();
            entries.push((key, value));
            self.skip_ws();
            match self.peek() {
                Some(',') => {
                    self.i += 1;
                }
                Some('}') => {
                    self.i += 1;
                    break;
                }
                other => panic!("expected , or }} in JSON object, got {other:?}"),
            }
        }
        Json::Object(entries)
    }

    fn parse_array(&mut self) -> Json {
        self.expect('[');
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(']') {
            self.i += 1;
            return Json::Array(items);
        }
        loop {
            items.push(self.parse_value());
            self.skip_ws();
            match self.peek() {
                Some(',') => {
                    self.i += 1;
                }
                Some(']') => {
                    self.i += 1;
                    break;
                }
                other => panic!("expected , or ] in JSON array, got {other:?}"),
            }
        }
        Json::Array(items)
    }

    fn parse_hex4(&mut self) -> u32 {
        let mut value: u32 = 0;
        for _ in 0..4 {
            let c = self.peek().expect("truncated \\u escape in JSON string");
            self.i += 1;
            value = value * 16 + c.to_digit(16).expect("bad hex digit in JSON string");
        }
        value
    }

    fn parse_string(&mut self) -> String {
        self.expect('"');
        let mut out = String::new();
        loop {
            let c = self.peek().expect("unterminated JSON string");
            self.i += 1;
            match c {
                '"' => break,
                '\\' => {
                    let esc = self.peek().expect("truncated JSON escape");
                    self.i += 1;
                    match esc {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{0008}'),
                        'f' => out.push('\u{000C}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let mut code = self.parse_hex4();
                            if (0xD800..0xDC00).contains(&code) {
                                assert_eq!(self.peek(), Some('\\'));
                                assert_eq!(self.chars.get(self.i + 1).copied(), Some('u'));
                                self.i += 2;
                                let low = self.parse_hex4();
                                code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                            }
                            out.push(char::from_u32(code).expect("invalid \\u escape in JSON"));
                        }
                        other => panic!("unsupported JSON escape \\{other}"),
                    }
                }
                _ => out.push(c),
            }
        }
        out
    }

    fn parse_number(&mut self) -> Json {
        let start = self.i;
        if self.peek() == Some('-') {
            self.i += 1;
        }
        while matches!(self.peek(), Some(c) if c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-'))
        {
            self.i += 1;
        }
        let raw: String = self.chars[start..self.i].iter().collect();
        if raw.contains(['.', 'e', 'E']) {
            Json::Float(raw.parse().expect("bad JSON float"))
        } else {
            Json::Int(raw.parse().expect("bad JSON int"))
        }
    }
}

pub fn parse_json(text: &str) -> Json {
    let mut parser = JsonParser::new(text);
    let value = parser.parse_value();
    parser.skip_ws();
    assert_eq!(parser.i, parser.chars.len(), "trailing data in JSON");
    value
}
