# Changelog

## [0.1.0] - 2026-12-29

- Initial Rust implementation of StoreString: zero dependencies,
  `no_std`-capable, MSRV 1.70.
- Parse and serialize values and `!`-framed chunk streams,
  matching the shared conformance corpus.
- Sandbox-safe by design: finite budgets on depth, elements, and
  input size; no arbitrary sends or unbounded nesting.
