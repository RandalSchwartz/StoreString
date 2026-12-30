//! Conformance tests against the shared corpus in `../conformance/`.
//!
//! Mirrors the JavaScript/Dart runners: every case name from the corpus
//! is included in failure output, valid cases round-trip through
//! `stringify` (and `stringify_chunks` for frames), and a truncated
//! trailing chunk must be rejected.

use std::path::PathBuf;

use storestring::{
    parse, parse_chunks, parse_chunks_with_options, parse_with_options, stringify,
    stringify_chunks, ParseOptions, StoreChunk, StoreRecord, Value,
};

mod common;

use common::json::{parse_json, Json};

fn conformance_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../conformance")
        .join(name)
}

fn load_cases(name: &str) -> Vec<Json> {
    let text = std::fs::read_to_string(conformance_path(name))
        .unwrap_or_else(|e| panic!("cannot read conformance/{name}: {e}"));
    match parse_json(&text) {
        Json::Array(cases) => cases,
        _ => panic!("conformance/{name} must be a JSON array"),
    }
}

fn case_name(case: &Json) -> String {
    match case.get("name") {
        Some(Json::Str(name)) => name.clone(),
        _ => panic!("conformance case is missing its \"name\" field"),
    }
}

fn case_str<'a>(case: &'a Json, key: &str, name: &str) -> &'a str {
    match case.get(key) {
        Some(Json::Str(s)) => s,
        _ => panic!("case {name}: missing string field \"{key}\""),
    }
}

/// Converts a parsed `Value` into the corpus's tagged JSON shape.
fn tagged(v: &Value) -> Json {
    match v {
        Value::Nil => Json::Object(vec![("type".into(), Json::Str("nil".into()))]),
        Value::Bool(b) => Json::Object(vec![
            ("type".into(), Json::Str("bool".into())),
            ("value".into(), Json::Bool(*b)),
        ]),
        Value::Int(n) => Json::Object(vec![
            ("type".into(), Json::Str("int".into())),
            ("value".into(), Json::Int(*n)),
        ]),
        Value::Float(f) => Json::Object(vec![
            ("type".into(), Json::Str("float".into())),
            ("value".into(), Json::Float(*f)),
        ]),
        Value::String(s) => Json::Object(vec![
            ("type".into(), Json::Str("string".into())),
            ("value".into(), Json::Str(s.clone())),
        ]),
        Value::Symbol(s) => Json::Object(vec![
            ("type".into(), Json::Str("symbol".into())),
            ("value".into(), Json::Str(s.clone())),
        ]),
        Value::Char(c) => Json::Object(vec![
            ("type".into(), Json::Str("char".into())),
            ("value".into(), Json::Str(c.to_string())),
        ]),
        Value::Bytes(data) => Json::Object(vec![
            ("type".into(), Json::Str("bytes".into())),
            (
                "value".into(),
                Json::Array(data.iter().map(|b| Json::Int(i64::from(*b))).collect()),
            ),
        ]),
        Value::Array(items) => Json::Object(vec![
            ("type".into(), Json::Str("array".into())),
            (
                "value".into(),
                Json::Array(items.iter().map(tagged).collect()),
            ),
        ]),
        Value::Set(items) => Json::Object(vec![
            ("type".into(), Json::Str("set".into())),
            (
                "value".into(),
                Json::Array(items.iter().map(tagged).collect()),
            ),
        ]),
        Value::Dict(entries) => Json::Object(vec![
            ("type".into(), Json::Str("dict".into())),
            (
                "entries".into(),
                Json::Array(
                    entries
                        .iter()
                        .map(|(k, val)| Json::Array(vec![tagged(k), tagged(val)]))
                        .collect(),
                ),
            ),
        ]),
        Value::Association(key, value) => Json::Object(vec![
            ("type".into(), Json::Str("assoc".into())),
            ("key".into(), tagged(key)),
            ("value".into(), tagged(value)),
        ]),
        Value::Point(x, y) => Json::Object(vec![
            ("type".into(), Json::Str("point".into())),
            ("x".into(), tagged(x)),
            ("y".into(), tagged(y)),
        ]),
        Value::Record(StoreRecord { class_name, fields }) => Json::Object(vec![
            ("type".into(), Json::Str("record".into())),
            ("class".into(), Json::Str(class_name.clone())),
            (
                "fields".into(),
                Json::Object(
                    fields
                        .iter()
                        .map(|(k, val)| (k.clone(), tagged(val)))
                        .collect(),
                ),
            ),
        ]),
    }
}

#[test]
fn valid_cases() {
    for case in load_cases("valid.json") {
        let name = case_name(&case);
        let input = case_str(&case, "input", &name);
        let expected = case.get("expected").expect("missing expected");

        let parsed = parse(input).unwrap_or_else(|e| panic!("valid: {name}: parse failed: {e}"));
        assert_eq!(&tagged(&parsed), expected, "valid: {name}");

        // Round-trip stringify -> parse
        let encoded =
            stringify(&parsed).unwrap_or_else(|e| panic!("valid: {name}: stringify failed: {e}"));
        let reparsed = parse(&encoded)
            .unwrap_or_else(|e| panic!("valid: {name}: reparse of {encoded:?} failed: {e}"));
        assert_eq!(
            tagged(&reparsed),
            tagged(&parsed),
            "valid: {name} (round-trip)"
        );
    }
}

#[test]
fn invalid_cases() {
    for case in load_cases("invalid.json") {
        let name = case_name(&case);
        let input = case_str(&case, "input", &name);
        assert!(
            parse(input).is_err(),
            "invalid: {name}: expected parse error for {input:?}"
        );
    }
}

fn chunks_to_json(frames: &[StoreChunk]) -> Json {
    Json::Array(
        frames
            .iter()
            .map(|f| {
                Json::Object(vec![
                    (
                        "header".into(),
                        f.header.as_ref().map(tagged).unwrap_or(Json::Null),
                    ),
                    ("value".into(), tagged(&f.value)),
                ])
            })
            .collect(),
    )
}

#[test]
fn chunk_cases() {
    for case in load_cases("chunks.json") {
        let name = case_name(&case);
        let input = case_str(&case, "input", &name);
        let expected = case.get("expected").expect("missing expected");

        let frames =
            parse_chunks(input).unwrap_or_else(|e| panic!("chunks: {name}: parse failed: {e}"));
        assert_eq!(&chunks_to_json(&frames), expected, "chunks: {name}");

        // Round-trip chunks
        let encoded = stringify_chunks(&frames)
            .unwrap_or_else(|e| panic!("chunks: {name}: stringify failed: {e}"));
        let reparsed = parse_chunks(&encoded)
            .unwrap_or_else(|e| panic!("chunks: {name}: reparse failed: {e}"));
        assert_eq!(
            chunks_to_json(&reparsed),
            chunks_to_json(&frames),
            "chunks: {name} (round-trip)"
        );
    }
}

#[test]
fn rejects_truncated_trailing_chunk() {
    assert!(parse_chunks("#(1 2)! Dictionary new at: #a put: 1").is_err());
}

#[test]
fn arrays_containing_empty_containers_are_not_pure_literals() {
    // Regression: the single-pass purity walk skipped empty
    // `Set`/`Dict`/`Record` children (`is_container` is false for
    // them), leaving the enclosing array's accumulator `true`, so
    // `Array([Set([])])` serialized as the pure literal
    // `#((Set new))` — which reparses as nested symbol arrays,
    // silently corrupting types on round-trip.
    for (input, canonical) in [
        (
            "(Array with: Set new)",
            "(OrderedCollection new add: (Set new); yourself)",
        ),
        (
            "(Array with: Dictionary new)",
            "(OrderedCollection new add: (Dictionary new); yourself)",
        ),
        (
            "(Array with: Foo new)",
            "(OrderedCollection new add: (Foo new); yourself)",
        ),
        (
            "(Array with: (Array with: Set new))",
            "(OrderedCollection new add: (OrderedCollection new add: (Set new); yourself); yourself)",
        ),
        ("(Set new add: #(1 2); yourself)", "(Set new add: #(1 2); yourself)"),
    ] {
        let v = parse(input).unwrap();
        assert_eq!(stringify(&v).unwrap(), canonical, "{input}");
        assert_eq!(parse(canonical).unwrap(), v, "{input} round-trip");
    }
    // Hand-built equivalents (empty containers built directly).
    for v in [
        Value::Array(vec![Value::Set(vec![])]),
        Value::Array(vec![Value::Dict(vec![])]),
        Value::Array(vec![Value::Record(StoreRecord::new("Foo"))]),
    ] {
        let encoded = stringify(&v).unwrap();
        assert!(
            encoded.starts_with("(OrderedCollection new add: "),
            "{v:?} -> {encoded}"
        );
        assert_eq!(parse(&encoded).unwrap(), v, "{v:?} round-trip");
    }
}

#[test]
fn canon_ordering_compares_siblings_after_equal_nested_containers() {
    // Regression: `cmp_value`'s `CmpWork::Len` arm returned
    // `la.cmp(&lb)` unconditionally. A nested container's `Len`
    // sits above the outer container's remaining sibling pairs on
    // the work stack, so equal nested contents aborted the whole
    // comparison as `Equal` before later siblings were compared:
    // `#((1) 10)` vs `#((1) 20)` looked equal, making `stringify`
    // reject valid distinct Set elements / Dict keys as duplicates
    // and making the parser's AVL index insert true duplicates.
    let set = parse("(Set new add: #((1) 10); add: #((1) 20); add: #((1) 20); yourself)").unwrap();
    let Value::Set(ref items) = set else {
        panic!("expected Set, got {set:?}");
    };
    assert_eq!(items.len(), 2, "{set:?}");
    assert!(items.contains(&parse("#((1) 10)").unwrap()));
    assert!(items.contains(&parse("#((1) 20)").unwrap()));
    assert_eq!(parse(&stringify(&set).unwrap()).unwrap(), set);

    let dict =
        parse("(Dictionary new at: #((1) 10) put: 1; at: #((1) 20) put: 2; at: #((1) 20) put: 3; yourself)")
            .unwrap();
    let Value::Dict(ref entries) = dict else {
        panic!("expected Dict, got {dict:?}");
    };
    assert_eq!(entries.len(), 2, "{dict:?}");
    let key20 = parse("#((1) 20)").unwrap();
    assert!(
        entries
            .iter()
            .any(|(k, v)| *k == key20 && *v == Value::Int(3)),
        "{dict:?} must hold #((1) 20) -> 3 (updated in place)"
    );
    assert_eq!(parse(&stringify(&dict).unwrap()).unwrap(), dict);

    // Same shape through every other container kind, held in a Set
    // so `CanonRef` ordering decides distinctness.
    for input in [
        "(Set new add: (#(1) -> 10); add: (#(1) -> 20); yourself)",
        "(Set new add: (#(1) @ 10); add: (#(1) @ 20); yourself)",
        "(Set new add: (Foo a: #(1) b: 10); add: (Foo a: #(1) b: 20); yourself)",
        "(Set new add: (Dictionary new at: #(1) put: 10; yourself); add: (Dictionary new at: #(1) put: 20; yourself); yourself)",
    ] {
        let v = parse(input).unwrap();
        let Value::Set(ref items) = v else {
            panic!("expected Set, got {v:?}");
        };
        assert_eq!(items.len(), 2, "{input}: {v:?}");
        assert_eq!(parse(&stringify(&v).unwrap()).unwrap(), v, "{input}");
    }
}

#[test]
fn chunk_bodies_ending_in_whitespace_char_literals_round_trip() {
    // Regression: chunk bodies were trimmed before lexing, which
    // stripped a trailing whitespace character literal's payload
    // (`$ ` -> `$`, unterminated). Bodies are now passed untrimmed
    // and the lexer skips surrounding whitespace itself.
    for (input, value) in [
        ("$ !", Value::Char(' ')),
        ("($ )!", Value::Char(' ')),
        ("$\t!", Value::Char('\t')),
        ("$\n!\n", Value::Char('\n')),
        ("$\r!", Value::Char('\r')),
        (
            "1 -> $ !",
            Value::association(Value::Int(1), Value::Char(' ')),
        ),
        ("Array with: $ !", Value::Array(vec![Value::Char(' ')])),
    ] {
        let frames = parse_chunks(input).unwrap();
        assert_eq!(frames.len(), 1, "{input:?}");
        assert_eq!(frames[0].header, None, "{input:?}");
        assert_eq!(frames[0].value, value, "{input:?}");
        let encoded = stringify_chunks(&frames).unwrap();
        assert_eq!(parse_chunks(&encoded).unwrap(), frames, "{input:?}");
    }
    // Whitespace character as a chunk header, and at the end of a
    // compound keyword send.
    for input in ["!$\t!\n42!", "Foo a: $ !"] {
        let frames = parse_chunks(input).unwrap();
        let encoded = stringify_chunks(&frames).unwrap();
        assert_eq!(parse_chunks(&encoded).unwrap(), frames, "{input:?}");
    }
    let frames = parse_chunks("!$\t!\n42!").unwrap();
    assert_eq!(frames[0].header, Some(Value::Char('\t')));
    assert_eq!(frames[0].value, Value::Int(42));
}

#[test]
fn large_leaves_in_cascades_fit_default_element_budget() {
    // Regression: a `yourself;` clone was charged at raw byte
    // length, falsely rejecting >1 MiB leaves under default
    // options. The cascade-root clone was dead (moved instead);
    // real retained-receiver clones are charged at scaled weight
    // (bytes / size_of::<Value>()), which still bounds repetition.
    let big = "a".repeat(1_100_000);
    match parse(&format!("'{big}' yourself; yourself")).unwrap() {
        Value::String(ref s) => assert_eq!(s.len(), 1_100_000),
        other => panic!("expected String, got {other:?}"),
    }
    match parse(&format!("1 @ '{big}' yourself; yourself")).unwrap() {
        Value::Int(1) => {}
        other => panic!("expected Int(1), got {other:?}"),
    }
    match parse(&format!("'{big}' @ 1; yourself")).unwrap() {
        Value::String(ref s) => assert_eq!(s.len(), 1_100_000),
        other => panic!("expected String, got {other:?}"),
    }
    // Each `@` cascade segment really clones the retained leaf at
    // scaled weight (200_000 / size_of::<Value>() per clone, which
    // varies by rustc's enum layout); even two clones far exceed
    // a 2000-element budget on any layout.
    let options = ParseOptions::default().with_max_elements(2000);
    let expr = format!("'{}' @ 1; @ 2", "a".repeat(200_000));
    assert!(parse_with_options(&expr, options).is_err());
}

// ---------------------------------------------------------------------------
// Rust-specific contracts pinned down where the corpus is silent:
// integer range (SPEC is unsettled; JS rounds past 2^53), float
// round-tripping, and the configurable depth limit.
// ---------------------------------------------------------------------------

#[test]
fn integer_range_is_i64_and_overflow_is_an_error() {
    assert_eq!(parse("9223372036854775807").unwrap(), Value::Int(i64::MAX));
    assert_eq!(parse("-9223372036854775808").unwrap(), Value::Int(i64::MIN));
    assert!(parse("9223372036854775808").is_err());
    assert!(parse("-9223372036854775809").is_err());
    assert!(parse("16rFFFFFFFFFFFFFFFFF").is_err()); // > i64::MAX
}

#[test]
fn floats_round_trip_as_floats() {
    let parsed = parse("200.0").unwrap();
    assert_eq!(parsed, Value::Float(200.0));
    let encoded = stringify(&parsed).unwrap();
    assert_eq!(parse(&encoded).unwrap(), parsed);
}

#[test]
fn depth_limit_is_enforced_and_configurable() {
    let deeply_nested = format!("{}1{}", "#(".repeat(70), ")".repeat(70));
    assert!(
        parse(&deeply_nested).is_err(),
        "default depth 64 must reject"
    );
    let options = ParseOptions {
        max_depth: 128,
        ..ParseOptions::default()
    };
    assert!(parse_with_options(&deeply_nested, options).is_ok());
}

#[test]
fn binary_chain_depth_is_bounded() {
    // Each binary operator nests the accumulated Point/Association one
    // level deeper; a chain longer than max_depth must be rejected
    // outright (found by libFuzzer: the parenthesized stringification
    // of an over-long chain exceeded the depth limit on reparse).
    let at_max = format!("1{}", " @ 1".repeat(64));
    let parsed = parse(&at_max).expect("64-link chain parses");
    let encoded = stringify(&parsed).unwrap();
    assert_eq!(
        parse(&encoded).unwrap(),
        parsed,
        "64-link chain round-trips"
    );

    let over_max = format!("1{}", " @ 1".repeat(65));
    assert!(parse(&over_max).is_err(), "65-link chain exceeds depth 64");
}

#[test]
fn dangling_header_chunk_is_rejected() {
    assert!(parse_chunks("!Event kind: #done!").is_err());
}

#[test]
fn add_all_accepts_arrays_and_sets() {
    let parsed =
        parse("(Set new addAll: #(1 2); addAll: (Set new add: 2; add: 3; yourself); yourself)")
            .unwrap();
    assert_eq!(
        parsed,
        Value::Set(vec![Value::Int(1), Value::Int(2), Value::Int(3)])
    );
}

#[test]
fn chunks_honor_max_depth() {
    let input = format!("{}1{}!", "#(".repeat(70), ")".repeat(70));
    assert!(parse_chunks(&input).is_err());
    let options = ParseOptions {
        max_depth: 128,
        ..ParseOptions::default()
    };
    assert!(parse_chunks_with_options(&input, options).is_ok());
}

// Regression cases from code review: semantic depth must be measured on
// the constructed value so canonical stringification (which wraps every
// record/association/point/collection in parens) reparses within budget.
#[test]
fn deep_record_assoc_and_array_chains_round_trip_at_limit() {
    // Exactly 64 parenthesized records around a scalar: structural
    // depth 64, the default limit (boundary must parse and round-trip).
    let mut records = "1".to_string();
    for _ in 0..64 {
        records = format!("(Foo a: {records})");
    }
    let parsed = parse(&records).expect("64-deep records parse");
    let encoded = stringify(&parsed).unwrap();
    assert_eq!(parse(&encoded).unwrap(), parsed, "record chain round-trips");

    // One wrap more (64 parenthesized records under an unparenthesized
    // root send = 65 levels) must be rejected, not panic on reparse.
    let too_deep = format!("Foo a: {records}");
    assert!(parse(&too_deep).is_err(), "65-deep records exceed depth 64");

    // 63 associations over an empty Dictionary leaf: depth 1 + 63 = 64.
    let assoc = format!("Dictionary new{}", " -> 1".repeat(63));
    let parsed = parse(&assoc).expect("63-assoc chain parses");
    let encoded = stringify(&parsed).unwrap();
    assert_eq!(parse(&encoded).unwrap(), parsed, "assoc chain round-trips");
    let assoc_over = format!("Dictionary new{}", " -> 1".repeat(64));
    assert!(
        parse(&assoc_over).is_err(),
        "64-assoc chain exceeds depth 64"
    );

    // 63 Array-with wraps around a point (depth 1): 1 + 63 = 64, the
    // exact limit. Stringification must reparse within the same budget.
    let mut arrays = "(1 @ 2)".to_string();
    for _ in 0..63 {
        arrays = format!("(Array with: {arrays})");
    }
    let parsed = parse(&arrays).expect("64-deep arrays parse");
    let encoded = stringify(&parsed).unwrap();
    assert_eq!(parse(&encoded).unwrap(), parsed, "array chain round-trips");

    let arrays_over = format!("(Array with: {arrays})");
    assert!(
        parse(&arrays_over).is_err(),
        "65-deep arrays exceed depth 64"
    );
}

#[test]
fn record_field_order_and_overwrite_position() {
    let v = parse("MethodContext sender: nil target: #T pc: 80").unwrap();
    let Value::Record(r) = &v else {
        panic!("expected record")
    };
    let keys: Vec<&str> = r.fields.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["sender", "target", "pc"]);

    // Builder cascade: overwriting `name` keeps its original position.
    let v = parse("User new name: 'a'; role: #r; name: 'b'; yourself").unwrap();
    let Value::Record(r) = &v else {
        panic!("expected record")
    };
    let keys: Vec<&str> = r.fields.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["name", "role"]);
    assert_eq!(r.get("name"), Some(&Value::String("b".to_string())));

    // Keyword constructor duplicates likewise keep first position.
    let v = parse("User name: 'a' role: #r name: 'b'").unwrap();
    let Value::Record(r) = &v else {
        panic!("expected record")
    };
    let keys: Vec<&str> = r.fields.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["name", "role"]);
}

#[test]
fn chunk_header_state_machine() {
    // Lone '!' with no completed payload is a truncated write.
    assert!(parse_chunks("!").is_err());
    assert!(parse_chunks("!  \n").is_err());
    // Trailing fileout terminator after a payload is fine.
    assert!(parse_chunks("#(1)! !\n").is_ok());
    // Consecutive headers: first is dangling.
    assert!(parse_chunks("!H1 a: 1!\n!H2 b: 2!\n42!").is_err());
    // Header must not bleed across an empty terminator chunk.
    assert!(parse_chunks("!H1 a: 1!\n! !\n42!").is_err());
    // Header cut off by EOF is truncated.
    assert!(parse_chunks("!H1 a: 1!\n!").is_err());
}

#[test]
fn stringify_rejects_invalid_records_and_duplicates() {
    for name in [
        "Dictionary",
        "Set",
        "Array",
        "lowercase",
        "",
        "Foo Bar",
        "Foo:Bar",
    ] {
        let v = Value::Record(StoreRecord::new(name));
        assert!(
            stringify(&v).is_err(),
            "class name {name:?} must be rejected"
        );
    }
    assert!(stringify(&Value::Record(StoreRecord::new("Foo_Bar1"))).is_ok());

    let mut bad_field = StoreRecord::new("Foo");
    bad_field
        .fields
        .push(("bad-field".to_string(), Value::Int(1)));
    assert!(stringify(&Value::Record(bad_field)).is_err());

    let mut dup_field = StoreRecord::new("Foo");
    dup_field.fields.push(("a".to_string(), Value::Int(1)));
    dup_field.fields.push(("a".to_string(), Value::Int(2)));
    assert!(stringify(&Value::Record(dup_field)).is_err());

    let dup_set = Value::Set(vec![Value::Int(1), Value::Int(1)]);
    assert!(stringify(&dup_set).is_err());

    let dup_dict = Value::Dict(vec![
        (Value::Symbol("a".to_string()), Value::Int(1)),
        (Value::Symbol("a".to_string()), Value::Int(2)),
    ]);
    assert!(stringify(&dup_dict).is_err());
}

#[test]
fn errors_carry_source_offsets() {
    let e = parse("Dictionary").unwrap_err();
    assert_eq!(e.offset(), Some(0));

    let input = "OrderedCollection foo: 1";
    let e = parse(input).unwrap_err();
    assert_eq!(e.offset(), Some(input.find("foo:").unwrap()));

    let input = "OrderedCollection new add: Dictionary; yourself";
    let e = parse(input).unwrap_err();
    assert_eq!(e.offset(), Some(input.find("Dictionary").unwrap()));
}

#[test]
fn input_and_element_budgets_are_enforced() {
    let small_input = ParseOptions {
        max_input_bytes: 1,
        ..ParseOptions::default()
    };
    assert!(parse_with_options("42", small_input).is_err());
    assert!(parse_chunks_with_options("42!", small_input).is_err());

    let few_elements = ParseOptions {
        max_elements: 2,
        ..ParseOptions::default()
    };
    assert!(parse_with_options("#(1 2 3)", few_elements).is_err());
    let three_elements = ParseOptions {
        max_elements: 3,
        ..ParseOptions::default()
    };
    assert!(parse_with_options("#(1 2 3)", three_elements).is_ok());
}

#[test]
fn element_budget_bounds_binary_trees_new_and_chunk_streams() {
    fn balanced(depth: usize) -> String {
        if depth == 0 {
            return "1".to_string();
        }
        let s = balanced(depth - 1);
        format!("({s} @ {s})")
    }

    // A balanced `@` tree of depth d has 2^d leaves but only d levels of
    // depth; each binary send must charge one element or the budget is
    // bypassed exponentially. Depth 3 = 7 binary nodes.
    let ten = ParseOptions {
        max_elements: 10,
        ..ParseOptions::default()
    };
    assert!(parse_with_options(&balanced(3), ten).is_ok());
    assert!(parse_with_options(&balanced(4), ten).is_err());
    assert!(parse_with_options(&balanced(20), ten).is_err());

    // `new` constructs a collection/record node and charges one.
    let zero = ParseOptions {
        max_elements: 0,
        ..ParseOptions::default()
    };
    assert!(parse_with_options("Dictionary new", zero).is_err());
    assert!(parse_with_options("Foo new", zero).is_err());
    let one = ParseOptions {
        max_elements: 1,
        ..ParseOptions::default()
    };
    assert!(parse_with_options("Dictionary new", one).is_ok());

    // Chunk streams share one budget across frames (one per frame plus
    // each body's elements): three scalar frames need max_elements >= 3.
    let two = ParseOptions {
        max_elements: 2,
        ..ParseOptions::default()
    };
    assert!(parse_chunks_with_options("1!1!1!", two).is_err());
    let three = ParseOptions {
        max_elements: 3,
        ..ParseOptions::default()
    };
    assert!(parse_chunks_with_options("1!1!1!", three).is_ok());

    // Elements accumulate across chunk bodies rather than resetting.
    let three_only = ParseOptions {
        max_elements: 3,
        ..ParseOptions::default()
    };
    assert!(parse_chunks_with_options("#(1 2)!#(1 2)!", three_only).is_err());
}

#[test]
fn underscore_keyword_selector_is_rejected_at_parse() {
    // `_: ` in any selector segment is the forbidden standalone `_`
    // assignment operator (SPEC 2.4), not a record field name; parsing
    // must reject it (stringify already rejects a "_" field).
    for input in [
        "Foo _: 1",
        "Foo new _: 1; yourself",
        "Foo _:a: 1 2",
        "Foo a:_: 1 2",
    ] {
        let e = parse(input).unwrap_err();
        assert!(e.offset().is_some(), "{input:?} must carry an offset");
    }
    assert_eq!(parse("Foo _: 1").unwrap_err().offset(), Some(4));

    // Longer identifiers containing underscores are ordinary fields.
    assert!(parse("Foo a_: 1").is_ok());
    assert!(parse("Foo _a: 1").is_ok());
    assert!(parse("Foo foo_bar: 1").is_ok());

    // `#_` remains valid symbol data.
    assert_eq!(parse("#_").unwrap(), Value::Symbol("_".to_string()));
}

#[test]
fn stringify_rejects_signed_zero_duplicates() {
    // `0.0 == -0.0` under f64 equality (the parser's set/dict identity),
    // so a hand-built collection holding both must not serialize to
    // output that collapses to one entry on reparse.
    let set = Value::Set(vec![Value::Float(0.0), Value::Float(-0.0)]);
    assert!(stringify(&set).is_err());

    let nested = Value::Set(vec![
        Value::Array(vec![Value::Float(0.0)]),
        Value::Array(vec![Value::Float(-0.0)]),
    ]);
    assert!(stringify(&nested).is_err());

    let dict = Value::Dict(vec![
        (Value::Float(0.0), Value::Int(1)),
        (Value::Float(-0.0), Value::Int(2)),
    ]);
    assert!(stringify(&dict).is_err());

    let ok = Value::Set(vec![Value::Float(0.0), Value::Float(1.0)]);
    assert_eq!(parse(&stringify(&ok).unwrap()).unwrap(), ok);
}

#[test]
fn syntactic_recursion_cap_scales_with_max_depth() {
    // 300 grouping/array levels around a scalar: semantic depth is set
    // by the arrays, so max_depth 512 must admit what the old fixed
    // 256 cap rejected.
    let deep = format!("{}1{}", "#(".repeat(300), ")".repeat(300));
    let options = ParseOptions {
        max_depth: 512,
        ..ParseOptions::default()
    };
    assert!(parse_with_options(&deep, options).is_ok());
    assert!(parse(&deep).is_err());
}

#[test]
fn byte_arrays_and_grouping_parens_are_not_bounded_by_element_budget() {
    // A `#[...]` literal is one constructed node; its size is governed
    // by `max_input_bytes`, not by `max_elements`. (Regression: the old
    // pre-parser token budget rejected large byte arrays even under
    // `ParseOptions::default()`.)
    let bytes = format!("#[{}]", "0 ".repeat(2000).trim_end());
    let options = ParseOptions::default().with_max_elements(10);
    assert_eq!(
        parse_with_options(&bytes, options).unwrap(),
        Value::Bytes(vec![0; 2000])
    );

    // Grouping parens charge no elements, so a tight element budget
    // must not reject them; the syntactic cap follows `max_depth`
    // (600 parens need max_recursion >= 600, which max_depth 600 gives).
    // This runs on the standard test thread: consecutive grouping
    // parens unwind iteratively instead of consuming call-stack frames.
    let deep = format!("{}1{}", "(".repeat(600), ")".repeat(600));
    let options = ParseOptions::default()
        .with_max_depth(600)
        .with_max_elements(0);
    assert_eq!(parse_with_options(&deep, options).unwrap(), Value::Int(1));

    // Deeply nested literal arrays likewise parse on a default stack.
    let deep_arrays = format!("{}1{}", "#(".repeat(600), ")".repeat(600));
    let options = ParseOptions::default().with_max_depth(600);
    match parse_with_options(&deep_arrays, options).unwrap() {
        Value::Array(_) => {}
        other => panic!("expected Array, got {other:?}"),
    }

    // Elements wrapped in parens inside a collection use more tokens
    // than any fixed tokens-per-element ratio, but still parse: the
    // budget counts constructed elements (2001 here), not tokens.
    let mut coll = String::from("(OrderedCollection new ");
    for i in 0..2000 {
        if i > 0 {
            coll.push_str("; ");
        }
        coll.push_str(&format!("add: (((( {i} ))))"));
    }
    coll.push_str("; yourself)");
    let options = ParseOptions::default().with_max_elements(3000);
    match parse_with_options(&coll, options).unwrap() {
        Value::Array(ref items) => assert_eq!(items.len(), 2000),
        other => panic!("expected Array, got {other:?}"),
    }

    // Direct unary `yourself` with no following cascade moves the
    // value instead of cloning it at subtree weight (which falsely
    // rejected large leaves under the default element budget).
    let big_string = format!("'{}' yourself", "a".repeat(1_000_001));
    match parse(&big_string).unwrap() {
        Value::String(ref s) => assert_eq!(s.len(), 1_000_001),
        other => panic!("expected String, got {other:?}"),
    }
}

#[test]
fn value_extractors_take_and_default() {
    let mut v = Value::String("hi".into());
    assert_eq!(v.take(), Value::String("hi".into()));
    assert_eq!(v, Value::Nil);
    assert_eq!(core::mem::take(&mut v), Value::Nil);
    assert_eq!(Value::default(), Value::Nil);

    assert_eq!(Value::String("x".into()).into_string(), Ok("x".into()));
    assert_eq!(Value::Symbol("y".into()).into_symbol(), Ok("y".into()));
    assert_eq!(Value::Bytes(vec![1, 2]).into_bytes(), Ok(vec![1, 2]));
    assert_eq!(Value::Int(3).into_string(), Err(Value::Int(3)));

    let (k, val) = Value::point(Value::Int(1), Value::Int(2))
        .into_point()
        .unwrap();
    assert_eq!((k, val), (Value::Int(1), Value::Int(2)));

    let record = Value::Record(StoreRecord {
        class_name: "Foo".into(),
        fields: vec![("a".into(), Value::Int(1))],
    })
    .into_record()
    .unwrap();
    assert_eq!(record.class_name, "Foo");
    assert_eq!(record.get("a"), Some(&Value::Int(1)));
}

#[test]
fn debug_and_clone_match_derived_format() {
    let v = parse(
        "(Foo a: (1 -> #[1 2]) b: #(1 'x' $c #s) \
         c: (Dictionary new at: #k put: (1 @ 2); yourself))",
    )
    .unwrap();
    assert_eq!(
        format!("{v:?}"),
        "Record(StoreRecord { class_name: \"Foo\", fields: \
         [(\"a\", Association(Int(1), Bytes([1, 2]))), \
         (\"b\", Array([Int(1), String(\"x\"), Char('c'), Symbol(\"s\")])), \
         (\"c\", Dict([(Symbol(\"k\"), Point(Int(1), Int(2)))]))] })"
    );
    assert_eq!(v.clone(), v);
}

#[test]
fn deep_record_round_trip_on_default_stack() {
    // 600-deep semantic nesting through a raised `max_depth` parses,
    // stringifies, and reparses on the standard test thread: parser
    // and serializer frames are heap-allocated, not call-stack frames.
    let mut s = "1".to_string();
    for _ in 0..600 {
        s = format!("(Foo a: {s})");
    }
    let options = ParseOptions::default().with_max_depth(600);
    let parsed = parse_with_options(&s, options).unwrap();
    let encoded = stringify(&parsed).unwrap();
    assert_eq!(parse_with_options(&encoded, options).unwrap(), parsed);
}

#[test]
fn stringify_handles_pathologically_deep_values() {
    // Hand-built trees can nest far beyond any parser-produced depth;
    // serialization is iterative, and dropping/comparing the tree is
    // iterative too, so none of these overflow the call stack.
    let mut v = Value::Int(1);
    for _ in 0..5000 {
        v = Value::Array(vec![v]);
    }
    let encoded = stringify(&v).unwrap();
    let options = ParseOptions::default().with_max_depth(8192);
    assert_eq!(parse_with_options(&encoded, options).unwrap(), v);
    // Iterative clone/debug handle the same depth without recursion.
    assert_eq!(v.clone(), v);
    assert!(format!("{v:?}").starts_with("Array([Array(["));

    // Ordinary depths still serialize and round-trip.
    let mut v = Value::Int(1);
    for _ in 0..60 {
        v = Value::Array(vec![v]);
    }
    assert_eq!(parse(&stringify(&v).unwrap()).unwrap(), v);
}

#[test]
fn nested_empty_literal_arrays_are_canonical() {
    // Inside a pure literal array the leading `#` is omitted for
    // nested arrays whether empty or not: `#(())`, not `#(#())`.
    assert_eq!(
        stringify(&parse("#(() (1 ()))").unwrap()).unwrap(),
        "#(() (1 ()))"
    );
    assert_eq!(stringify(&parse("#(())").unwrap()).unwrap(), "#(())");
    assert_eq!(stringify(&parse("#()").unwrap()).unwrap(), "#()");
    assert_eq!(
        stringify(&Value::Array(vec![Value::Array(vec![])])).unwrap(),
        "#(())"
    );
}

#[test]
fn chunk_errors_report_stream_offsets() {
    // Inner payload error: offset into the whole stream, not the body.
    let input = "42! Dictionary!";
    let e = parse_chunks(input).unwrap_err();
    assert_eq!(e.offset(), input.find("Dictionary"));

    // Inner header error, after a prior frame.
    let input = "42!\n!H a: Dictionary!";
    let e = parse_chunks(input).unwrap_err();
    assert_eq!(e.offset(), input.find("Dictionary"));

    // `!!` unescaping shifts body-relative offsets by one; the reported
    // offset must still land on the offending token in the stream.
    let input = "'!!'! Dictionary!";
    let e = parse_chunks(input).unwrap_err();
    assert_eq!(e.offset(), input.find("Dictionary"));

    // Dangling header reports the dangling header chunk's own start.
    let input = "!H1 a: 1!\n!H2 b: 2!\n42!";
    let e = parse_chunks(input).unwrap_err();
    assert_eq!(e.offset(), Some(0));

    // Lone trailing `!` reports that chunk's start.
    assert_eq!(parse_chunks("!").unwrap_err().offset(), Some(0));
}
