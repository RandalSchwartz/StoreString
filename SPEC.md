# StoreString Wire & Log Format Specification (v0.1 Draft)

**StoreString** is a cross-language, human-readable, sandbox-safe data transfer and streaming log format grounded in Smalltalk-80 `#storeString` expressions and `!`-delimited chunk fileout framing.

Every valid StoreString document and stream is syntactically valid Smalltalk-80, while restricting evaluation strictly to a finite, side-effect-free construction subset that any language can parse safely in ~250 lines without `eval`.

---

## 1. Design Goals

1. **Valid Smalltalk-80**: Any conforming StoreString payload evaluates natively in Squeak, Pharo, and Cuis.
2. **Sandbox-Safe**: Blocks (`[...]`), assignments (`:=`, `_`), temporaries (`|...|`), returns (`^`), and arbitrary method execution are forbidden and MUST be rejected at parse time.
3. **Richer Than JSON**: Native support for distinct symbols vs. strings, comments, byte arrays, sets, associations, points, and self-describing tagged records without `"__type__"` hacks.
4. **Crash-Safe Streaming**: Optional Smalltalk-80 `!`-chunk framing provides append-only streaming and envelope metadata (author, timestamp, category, causal parent) without outer JSON wrappers or newline-fragile NDJSON.
5. **Zero-Shot LLM Native**: Leverages 46 years of Smalltalk-80 training data already embedded in frontier language models.

---

## 2. Lexical Structure

Whitespace consists of spaces (`0x20`), tabs (`0x09`), carriage returns (`0x0D`), and line feeds (`0x0A`).

### 2.1 Comments
Double-quoted strings `"..."` are comments and may appear anywhere whitespace is permitted. Inside a comment, `""` represents a literal double quote. Comments are ignored during evaluation.

### 2.2 Literals
- **Nil**: `nil`
- **Booleans**: `true`, `false`
- **Integers**: Optional leading `-` followed by decimal digits (`0`, `42`, `-17`), or Smalltalk radix notation `<base>r<digits>` where `<base>` is `2..36` (for example `16rFF`, `2r1010`, `-16r2A`).
- **Floats**: Optional leading `-`, decimal digits with fractional part and/or exponent (`3.14`, `-0.5`, `1.5e-3`, `2.0e+10`).
- **Strings**: Single-quoted `'...'`. A literal single quote inside a string is escaped by doubling it (`'don''t'`). Raw newlines inside strings are permitted.
- **Characters**: `$` followed by a single Unicode code point (`$a`, `$!`, `$ `).
- **Symbols**:
  - Identifier symbol: `#` followed by an identifier or keyword selector (`#Target80`, `#at:put:`, `#foo_bar`).
  - Quoted symbol: `#'...'` using the same `''` escaping as strings (`#'hello world'`).
- **Literal Arrays**: `#(` followed by zero or more *literal array elements* and `)`. Inside `#(...)`:
  - Numbers, strings, characters, symbols, `true`, `false`, `nil`, and byte arrays parse as their normal literal values.
  - Bare identifiers (other than `true`, `false`, `nil`) parse as **Symbols** (matching Smalltalk-80 literal array semantics).
  - Nested `(...)` parses as a nested Literal Array (no extra `#` required).
- **Byte Arrays**: `#[` followed by zero or more whitespace-separated unsigned integers (`0..255`) and `]`.

### 2.3 Identifiers & Selectors
- **Identifier**: `[A-Za-z_][A-Za-z0-9_]*` (class names conventionally begin with an uppercase letter).
- **Keyword**: An identifier immediately followed by `:` (`at:`, `put:`, `sender:`).
- **Allowed Binary Selectors**: Only `->` (Association) and `@` (Point) are permitted in v0.1.

### 2.4 Forbidden Tokens
The following Smalltalk constructs MUST cause a parse error:
- Block delimiters `[` and `]` (outside `#[...]`)
- Assignment operators `:=` and standalone `_`
- Return operator `^`
- Temporary variable declarations `| ... |`
- Dynamic brace arrays `{ ... }` (non-Blue-Book Squeak extension; use `OrderedCollection` or `Array` instead)

---

## 3. Expression Grammar (EBNF)

```ebnf
Document      := Expression ;
Expression    := CascadeExpr ;

CascadeExpr   := KeywordExpr ( ';' Message )* ;
Message       := KeywordMsg | BinaryMsg | UnaryMsg ;

KeywordExpr   := BinaryExpr ( KeywordMsg )? ;
KeywordMsg    := ( Keyword BinaryExpr )+ ;

BinaryExpr    := UnaryExpr ( BinaryOp UnaryExpr )* ;
BinaryMsg     := BinaryOp UnaryExpr ;
BinaryOp      := '->' | '@' ;

UnaryExpr     := Primary ( Identifier )* ;
UnaryMsg      := Identifier ;

Primary       := Literal
               | Identifier
               | '(' Expression ')' ;
```

Precedence matches Smalltalk-80 exactly:
1. Parentheses `( ... )`
2. Unary messages (left-to-right)
3. Binary messages (`->`, `@`, left-to-right)
4. Keyword messages
5. Cascades (`;`, left-to-right, all targeting the original receiver of the first message in the cascade)

---

## 4. Safe Evaluation Semantics

### 4.1 Cascade Rule
In `receiver msg1; msg2; msg3`:
- `receiver` is evaluated once.
- `msg1`, `msg2`, and `msg3` are each sent to `receiver` in order.
- The value of the cascade expression is the result of the **last** message send (`msg3`).
- Sending `yourself` to any object returns that object unchanged.

### 4.2 Built-In Collection & Value Constructors

| Smalltalk Expression | Data Model Type | Allowed Messages |
| :--- | :--- | :--- |
| `Dictionary new`, `IdentityDictionary new` | Map / Dictionary | `at:put:`, `yourself` |
| `OrderedCollection new` | List / Array | `add:`, `addAll:`, `yourself` |
| `OrderedCollection with: a` (up to `with:with:with:with:`) | List / Array | `add:`, `yourself` |
| `Set new` | Set | `add:`, `addAll:`, `yourself` |
| `Set with: a` (up to `with:with:with:with:`) | Set | `add:`, `yourself` |
| `Array with: a` (up to `with:with:with:with:`) | List / Array | `yourself` |
| `a -> b` | Association (`key`, `value`) | `yourself` |
| `x @ y` | Point (`x`, `y`) | `yourself` |

Note: `at:put:` returns the inserted value (standard Smalltalk-80 semantics) and `add:` returns the added element. Always terminate mutation cascades with `; yourself` when the collection itself is the desired result.

### 4.3 Tagged Records (Extensible Domain Objects)
Any uppercase identifier not listed in Section 4.2 (for example `MethodContext`, `User`, `TicketSession`) is treated as a **Tagged Record** class:
- **Keyword constructor**: `MethodContext sender: nil target: #Target80 pc: 80` creates a `StoreRecord` with `className = "MethodContext"` and fields `{ sender: nil, target: #Target80, pc: 80 }` (stripping the trailing `:` from each keyword).
- **Builder cascade**: `User new name: 'Ward'; role: #inventor; yourself` creates a `StoreRecord` with `className = "User"` and fields `{ name: 'Ward', role: #inventor }` (each single-keyword setter `foo: val` sets field `foo` and returns `val`, while `yourself` returns the record).

### 4.4 Rejected Messages
Any message send not matched by Sections 4.2 or 4.3 (such as `Smalltalk quitPrimitive`, `OSProcess command: 'rm -rf /'`, or lowercase unknown receivers) MUST raise a parse/evaluation error.

---

## 5. Chunk / Fileout Stream Framing (`.st` / `.cs`)

For streaming wire protocols and append-only logs, StoreString supports Smalltalk-80 **chunk format**:

1. **Chunk Delimiter**: Each chunk ends with a single `!`. Inside a chunk, `!!` represents a literal `!`.
2. **Metadata Header Chunk**: A chunk immediately preceded by an extra `!` (so the chunk begins with `!` after optional whitespace) is a **metadata header** for the next payload chunk:
   ```smalltalk
   !Snapshot recordFor: 'checkpoint' stamp: 'rls 2026-12-13T17:30Z'!
   Dictionary new
     at: #target put: #Target80;
     at: #status put: #allGreen;
     yourself!
   ```
   The header body is parsed as a standard Safe StoreString expression (typically a Tagged Record such as `Snapshot recordFor: 'checkpoint' stamp: '...'`).
3. **Standalone Payload Chunk**: A chunk without a preceding header chunk yields a frame with `header = nil` and `value = <parsed payload>`.
4. **Empty Chunks**: Whitespace-only chunks between `!` delimiters are ignored (matching Smalltalk fileout category terminators `! !`).
5. **Truncation Safety**: If EOF is reached while inside a non-whitespace chunk without a closing `!`, the stream reader MUST report a truncation error for that incomplete frame while preserving all prior complete frames.

---

## 6. Canonical Stringify Rules

When serializing native values back to StoreString (`stringify`):
- `nil` → `nil`, booleans → `true` / `false`
- Integers / floats → standard decimal literals
- Strings → `'...'` with `'` doubled to `''`
- Symbols → `#ident` if valid identifier/keyword, else `#'...'`
- Byte arrays → `#[b0 b1 ...]`
- Empty list → `#()`, list of pure literals → `#(...)`, list containing non-literals → `(OrderedCollection new add: ...; yourself)`
- Sets → `(Set new add: ...; yourself)`
- Maps → `(Dictionary new at: ... put: ...; yourself)`
- Associations → `(k -> v)`
- Points → `(x @ y)`
- Tagged Records → `ClassName field1: val1 field2: val2` (or `ClassName new` if empty)

---

## 7. Security & Resource Limits

Conforming parsers MUST:
1. Never invoke host code evaluation (`eval`, `Function`, `Compiler evaluate:` on untrusted input).
2. Enforce a configurable maximum nesting depth (default: `64`).
3. Reject all forbidden tokens (Section 2.4) and non-allowlisted selectors (Section 4.4).
