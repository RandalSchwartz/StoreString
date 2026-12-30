#![no_main]

use libfuzzer_sys::fuzz_target;
use storestring::{parse_chunks, stringify_chunks};

fuzz_target!(|data: &[u8]| {
    let Ok(input) = std::str::from_utf8(data) else {
        return;
    };
    if let Ok(frames) = parse_chunks(input) {
        if let Ok(encoded) = stringify_chunks(&frames) {
            let reparsed = parse_chunks(&encoded)
                .unwrap_or_else(|e| panic!("stringified chunks do not reparse: {e}"));
            assert_eq!(
                reparsed, frames,
                "chunk round-trip mismatch via {encoded:?}"
            );
        }
    }
});
