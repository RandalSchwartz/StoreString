#![no_main]

use libfuzzer_sys::fuzz_target;
use storestring::{parse, stringify};

fuzz_target!(|data: &[u8]| {
    let Ok(input) = std::str::from_utf8(data) else {
        return;
    };
    if let Ok(value) = parse(input) {
        // Whatever parses must never panic the serializer, and anything
        // the serializer emits must parse back to the same value.
        // (Stringify may legitimately refuse non-finite floats such as
        // the `1e999` literal, so only round-trip on success.)
        if let Ok(encoded) = stringify(&value) {
            let reparsed = parse(&encoded)
                .unwrap_or_else(|e| panic!("stringified output does not reparse: {e}"));
            assert_eq!(reparsed, value, "round-trip mismatch via {encoded:?}");
        }
    }
});
