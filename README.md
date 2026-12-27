# StoreString

> *"We're using StoreString on the wire here."*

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

### Framed Chunk Stream (with Fileout Metadata)
```smalltalk
!Snapshot recordFor: 'checkpoint' stamp: 'rls 2026-12-13T17:30Z'!
Dictionary new
  at: #target put: #Target80;
  at: #status put: #allGreen;
  yourself!
```

## Repository Layout

- [`SPEC.md`](./SPEC.md) — The v0.1 Safe StoreString & Chunk Framing specification.
- [`conformance/`](./conformance/) — Language-agnostic golden test corpus (valid expressions, chunk streams, and rejected unsafe/malformed inputs).
- [`dart/`](./dart/) — Zero-dependency Dart reference implementation (`parse`, `stringify`, `parseChunks`, `stringifyChunks`).
- [`js/`](./js/) — Zero-dependency JavaScript (ESM, Node 22+) reference implementation.
- [`perl/`](./perl/) — Zero-dependency Perl 5 reference implementation (`parse`, `stringify`, `parse_chunks`, `stringify_chunks`).
- [`python/`](./python/) — Zero-dependency Python (3.10+, standard library only) reference implementation (`parse`, `stringify`, `parse_chunks`, `stringify_chunks`).

## Running Conformance Tests

```bash
# Dart
(cd dart && dart test)

# JavaScript (Node 22+)
node --test js/test/conformance.test.mjs

# Perl (5.14+, core modules only)
prove -Iperl/lib perl/t

# Python (3.10+, standard library only)
python3 -m unittest discover -s python/tests -v
```

## License

MIT — see [`LICENSE`](./LICENSE).
