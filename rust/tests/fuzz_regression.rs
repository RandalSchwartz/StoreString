//! Deterministic mutation fuzzing for stable toolchains.
//!
//! `cargo fuzz` (in `../fuzz/`) needs nightly + libFuzzer and is the
//! heavyweight campaign runner. This test is its always-on counterpart:
//! a seeded PRNG mutates seed expressions and asserts the invariants the
//! fuzz targets check — parsing never panics, and any value that
//! stringifies must reparse to an equal value. Same seed, same inputs,
//! every run, so a failure here is reproducible.
//!
//! Run the real thing with:
//! `cargo +nightly fuzz run parse` / `cargo +nightly fuzz run chunks`

use storestring::{parse, parse_chunks, stringify, stringify_chunks};

const PARSE_SEEDS: &[&str] = &[
    "\"Agent checkpoint\" MethodContext sender: nil target: #Target80 pc: 80",
    "(Dictionary new at: #branch put: 'main'; at: #tags put: (Set new add: #green; add: #verified; yourself); at: #bytes put: #[1 2 255]; yourself)",
    "#(0 42 -17 16rFF 2r1010 -16r2A 3.14 -0.5 1.5e-3 'don''t panic' $! #at:put: #'hello world' #[0 127 255] fred (1 2 nil true))",
    "User new name: 'Ward'; role: #inventor; yourself",
    "#origin -> (10@20)",
    "(OrderedCollection new add: (Set new add: #a; add: #b; yourself); add: 'done'; yourself)",
];

const CHUNK_SEEDS: &[&str] = &[
    "!Snapshot recordFor: 'checkpoint' stamp: 'rls 2026-12-13T17:30Z'!\nDictionary new at: #target put: #Target80; at: #note put: 'Hello!! World!!'; yourself!\n",
    "#(1 2 3)!\n!Event kind: #done!\nUser name: 'Ward' role: #inventor! !\n",
];

const FRAGMENTS: &[&str] = &[
    "#(",
    "#[",
    "#'",
    "'x'",
    "\"c\"",
    "->",
    "@",
    "; yourself",
    "add:",
    "16rFF",
    "$!",
    ":=",
    "[",
    "]",
    "yourself",
    "new",
    "999999999999999999999",
    "1e999",
    "'",
    "\"",
    "#",
    "(",
    ")",
    ";",
    "\n",
];

/// xorshift64* — tiny, deterministic, no dependencies.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }
}

fn mutate(rng: &mut Rng, seed: &str) -> String {
    let mut bytes: Vec<u8> = seed.as_bytes().to_vec();
    let mutations = 1 + rng.below(4);
    for _ in 0..mutations {
        if bytes.is_empty() {
            break;
        }
        match rng.below(5) {
            0 => {
                // replace a byte with a random byte from a fragment
                let frag = FRAGMENTS[rng.below(FRAGMENTS.len())].as_bytes();
                let pos = rng.below(bytes.len());
                bytes[pos] = frag[rng.below(frag.len())];
            }
            1 => {
                // insert a fragment
                let frag = FRAGMENTS[rng.below(FRAGMENTS.len())].as_bytes();
                let pos = rng.below(bytes.len() + 1);
                let tail: Vec<u8> = bytes.drain(pos..).collect();
                bytes.extend_from_slice(frag);
                bytes.extend(tail);
            }
            2 => {
                // delete a byte
                let pos = rng.below(bytes.len());
                bytes.remove(pos);
            }
            3 => {
                // truncate
                let pos = rng.below(bytes.len());
                bytes.truncate(pos);
            }
            _ => {
                // duplicate a slice
                let start = rng.below(bytes.len());
                let len = 1 + rng.below((bytes.len() - start).min(16));
                let slice: Vec<u8> = bytes[start..start + len].to_vec();
                let pos = rng.below(bytes.len() + 1);
                let tail: Vec<u8> = bytes.drain(pos..).collect();
                bytes.extend_from_slice(&slice);
                bytes.extend(tail);
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn check_parse(input: &str) {
    if let Ok(value) = parse(input) {
        if let Ok(encoded) = stringify(&value) {
            let reparsed = parse(&encoded)
                .unwrap_or_else(|e| panic!("stringified output does not reparse: {e}\ninput: {input:?}\nencoded: {encoded:?}"));
            assert_eq!(
                reparsed, value,
                "round-trip mismatch\ninput: {input:?}\nencoded: {encoded:?}"
            );
        }
    }
}

fn check_chunks(input: &str) {
    if let Ok(frames) = parse_chunks(input) {
        if let Ok(encoded) = stringify_chunks(&frames) {
            let reparsed = parse_chunks(&encoded).unwrap_or_else(|e| {
                panic!("stringified chunks do not reparse: {e}\ninput: {input:?}\nencoded: {encoded:?}")
            });
            assert_eq!(
                reparsed, frames,
                "chunk round-trip mismatch\ninput: {input:?}\nencoded: {encoded:?}"
            );
        }
    }
}

#[test]
fn mutated_parse_inputs_never_panic_and_round_trip() {
    let mut rng = Rng(0x5EED_0001);
    for _ in 0..4000 {
        let seed = PARSE_SEEDS[rng.below(PARSE_SEEDS.len())];
        check_parse(&mutate(&mut rng, seed));
    }
}

#[test]
fn mutated_chunk_inputs_never_panic_and_round_trip() {
    let mut rng = Rng(0x5EED_0002);
    for _ in 0..1500 {
        let seed = CHUNK_SEEDS[rng.below(CHUNK_SEEDS.len())];
        check_chunks(&mutate(&mut rng, seed));
    }
}
