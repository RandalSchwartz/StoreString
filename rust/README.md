# storestring

**StoreString** is a cross-language, sandbox-safe wire and streaming log format based on Smalltalk-80 `#storeString` expressions and `!`-delimited chunk fileout framing.

Every StoreString payload is valid Smalltalk-80, richer than JSON (symbols, sets, byte arrays, points, associations, comments, and self-describing tagged records), crash-safe for append-only streaming via `!` chunks, and baked into 46 years of Smalltalk corpora already known zero-shot by modern LLMs.

## Quick Example

### Single Value (`.st`)

```smalltalk
"Agent checkpoint state"
MethodContext
  sender: nil
  target: #Target80
  commitments: (Dictionary new
    at: #branch put: 'main';
    at: #tags put: (Set new add: #green; add: #verified; yourself);
    at: #bytes put: #[1 2 255];
    yourself)
```

Rust parses that payload and produces its canonical form:

```rust
use storestring::{parse, stringify};

let value = parse(r#"
"Agent checkpoint state"
MethodContext
  sender: nil
  target: #Target80
  commitments: (Dictionary new
    at: #branch put: 'main';
    at: #tags put: (Set new add: #green; add: #verified; yourself);
    at: #bytes put: #[1 2 255];
    yourself)
"#).unwrap();

assert_eq!(
    stringify(&value).unwrap(),
    concat!(
        "(MethodContext sender: nil target: #Target80 ",
        "commitments: (Dictionary new at: #branch put: 'main'; ",
        "at: #tags put: (Set new add: #green; add: #verified; yourself); ",
        "at: #bytes put: #[1 2 255]; yourself))",
    )
);
```

The same payload built from ordinary Rust structs — hand-map each struct to a `Value` (no derive):

```rust
use storestring::{parse, stringify, StoreRecord, Value};

struct Checkpoint {
    target: String,
    commitments: Commitments,
}

struct Commitments {
    branch: String,
    tags: Vec<String>,
    bytes: Vec<u8>,
}

impl From<Commitments> for Value {
    fn from(c: Commitments) -> Value {
        Value::Dict(vec![
            (Value::Symbol("branch".into()), Value::String(c.branch)),
            (
                Value::Symbol("tags".into()),
                Value::Set(c.tags.into_iter().map(Value::Symbol).collect()),
            ),
            (Value::Symbol("bytes".into()), Value::Bytes(c.bytes)),
        ])
    }
}

impl From<Checkpoint> for Value {
    fn from(c: Checkpoint) -> Value {
        let mut record = StoreRecord::new("MethodContext");
        record.set_field("sender", Value::Nil);
        record.set_field("target", Value::Symbol(c.target));
        record.set_field("commitments", Value::from(c.commitments));
        Value::Record(record)
    }
}

let checkpoint = Checkpoint {
    target: "Target80".into(),
    commitments: Commitments {
        branch: "main".into(),
        tags: vec!["green".into(), "verified".into()],
        bytes: vec![1, 2, 255],
    },
};

// The structs stringify to exactly this payload (shown formatted;
// `stringify` itself emits the canonical one-line form):
let expected = parse(r#"
    (MethodContext
      sender: nil
      target: #Target80
      commitments: (Dictionary new
        at: #branch put: 'main';
        at: #tags put: (Set new add: #green; add: #verified; yourself);
        at: #bytes put: #[1 2 255];
        yourself))
"#).unwrap();

assert_eq!(
    stringify(&Value::from(checkpoint)).unwrap(),
    stringify(&expected).unwrap()
);
```

### Framed Chunk Stream (with Fileout Metadata)

```smalltalk
!Snapshot recordFor: 'checkpoint' stamp: 'rls 2026-12-13T17:30Z'!
Dictionary new
  at: #target put: #Target80;
  at: #status put: #allGreen;
  yourself!
```

Rust parses that stream and writes it back out:

```rust
use storestring::{parse_chunks, stringify_chunks};

let stream = "!Snapshot recordFor: 'checkpoint' stamp: 'rls 2026-12-13T17:30Z'!\nDictionary new at: #target put: #Target80; at: #status put: #allGreen; yourself!\n";
let frames = parse_chunks(stream).unwrap();

assert_eq!(
    stringify_chunks(&frames).unwrap(),
    concat!(
        "!(Snapshot recordFor: 'checkpoint' stamp: 'rls 2026-12-13T17:30Z')!\n",
        "(Dictionary new at: #target put: #Target80; ",
        "at: #status put: #allGreen; yourself)!\n",
    )
);
```

Zero-dependency Rust crate providing `parse`, `stringify`, `parse_chunks`, and `stringify_chunks`. Run the conformance tests with `cargo test`.

## Benchmarks

`examples/perf.rs` times the general parse/stringify paths.
`examples/canon_bench.rs` counts allocations (counting global
allocator, best-of-5) on the `CanonRef` ordering paths used by
`stringify` duplicate validation and the parser's set/dict
indexes. From the repo root:

```sh
cargo run --release --manifest-path rust/Cargo.toml --example perf
cargo run --release --manifest-path rust/Cargo.toml --example canon_bench
```

`canon_bench` prints one line per workload, e.g.:

Allocation counts are deterministic; times vary by machine.

## License

MIT — see [LICENSE](https://github.com/jzombie/StoreString/blob/main/LICENSE).
