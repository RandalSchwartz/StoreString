from __future__ import annotations

from collections.abc import Iterable, Iterator, Mapping, MutableMapping, MutableSet
from dataclasses import dataclass, field
import math
import re
from typing import Any

__version__ = "0.1.0"

__all__ = [
    "StoreAssociation",
    "StoreChar",
    "StoreChunk",
    "StoreDict",
    "StorePoint",
    "StoreRecord",
    "StoreSet",
    "StoreStringError",
    "StoreSymbol",
    "parse",
    "parse_chunks",
    "stringify",
    "stringify_chunks",
]

_WS_STR = " \t\r\n"
_WS_CHARS = frozenset(_WS_STR)
_IDENT_SYMBOL_RE = re.compile(
    r"\A(?:[A-Za-z_][A-Za-z0-9_]*|(?:[A-Za-z_][A-Za-z0-9_]*:)+)\Z"
)
_IDENT_NAME_RE = re.compile(r"\A[A-Za-z_][A-Za-z0-9_]*\Z")
_RECORD_CLASS_RE = re.compile(r"\A[A-Z][A-Za-z0-9_]*\Z")
_BUILTIN_CLASSES = frozenset(
    ("Dictionary", "IdentityDictionary", "OrderedCollection", "Set", "Array")
)
_WITH_SELECTOR_RE = re.compile(r"\A(?:with:){1,4}\Z")
_UNSET = object()


class StoreStringError(ValueError):
    """Raised when StoreString input is malformed or uses disallowed constructs."""

    def __init__(self, message: str, pos: int | None = None) -> None:
        full = message if pos is None else f"{message} (at offset {pos})"
        super().__init__(full)
        self.message = message
        self.pos = pos


@dataclass(frozen=True)
class StoreSymbol:
    name: str

    def __post_init__(self) -> None:
        if not isinstance(self.name, str):
            object.__setattr__(self, "name", str(self.name))

    def __str__(self) -> str:
        return f"#{self.name}"


@dataclass(frozen=True)
class StoreChar:
    char: str

    def __post_init__(self) -> None:
        if not isinstance(self.char, str):
            object.__setattr__(self, "char", str(self.char))

    def __str__(self) -> str:
        return f"${self.char}"


@dataclass
class StoreAssociation:
    key: Any
    value: Any


@dataclass
class StorePoint:
    x: Any
    y: Any


@dataclass
class StoreRecord:
    class_name: str
    fields: dict[str, Any] = field(default_factory=dict)


@dataclass
class StoreChunk:
    value: Any
    header: Any = None


class StoreSet(MutableSet[Any]):
    """Insertion-ordered set keyed by canonical StoreString representation."""

    def __init__(self, iterable: Iterable[Any] = ()) -> None:
        self._items: dict[str, Any] = {}
        for item in iterable:
            self.add(item)

    def __contains__(self, value: object) -> bool:
        try:
            sig = stringify(value)
        except StoreStringError:
            return False
        return sig in self._items

    def __iter__(self) -> Iterator[Any]:
        return iter(self._items.values())

    def __len__(self) -> int:
        return len(self._items)

    def add(self, value: Any) -> None:
        sig = stringify(value)
        if sig not in self._items:
            self._items[sig] = value

    def discard(self, value: Any) -> None:
        try:
            sig = stringify(value)
        except StoreStringError:
            return
        self._items.pop(sig, None)

    def __repr__(self) -> str:
        return f"StoreSet({list(self._items.values())!r})"


class StoreDict(MutableMapping[Any, Any]):
    """Insertion-ordered dictionary supporting arbitrary StoreString keys."""

    def __init__(
        self,
        entries: Iterable[tuple[Any, Any]] | Mapping[Any, Any] = (),
    ) -> None:
        self._entries: dict[str, tuple[Any, Any]] = {}
        if isinstance(entries, Mapping):
            for k, v in entries.items():
                self[k] = v
        else:
            for k, v in entries:
                self[k] = v

    def __getitem__(self, key: Any) -> Any:
        sig = stringify(key)
        if sig not in self._entries:
            raise KeyError(key)
        return self._entries[sig][1]

    def __setitem__(self, key: Any, value: Any) -> None:
        sig = stringify(key)
        if sig in self._entries:
            orig_key, _ = self._entries[sig]
            self._entries[sig] = (orig_key, value)
        else:
            self._entries[sig] = (key, value)

    def __delitem__(self, key: Any) -> None:
        sig = stringify(key)
        if sig not in self._entries:
            raise KeyError(key)
        del self._entries[sig]

    def __iter__(self) -> Iterator[Any]:
        for k, _ in self._entries.values():
            yield k

    def __len__(self) -> int:
        return len(self._entries)

    def __repr__(self) -> str:
        pairs = ", ".join(f"{k!r}: {v!r}" for k, v in self._entries.values())
        return f"StoreDict({{{pairs}}})"


@dataclass(frozen=True)
class _ClassRef:
    name: str


@dataclass(frozen=True)
class _Token:
    type: str
    value: Any
    pos: int


@dataclass(frozen=True)
class _EvalResult:
    receiver: Any
    value: Any
    has_message: bool


def _is_ident_start(c: str) -> bool:
    return ("A" <= c <= "Z") or ("a" <= c <= "z") or c == "_"


def _is_ident_part(c: str) -> bool:
    return _is_ident_start(c) or ("0" <= c <= "9")


def _is_digit(c: str) -> bool:
    return "0" <= c <= "9"


def _is_upper(c: str) -> bool:
    return "A" <= c <= "Z"


def _is_alnum(c: str) -> bool:
    return ("0" <= c <= "9") or ("A" <= c <= "Z") or ("a" <= c <= "z")


def _tokenize(src: str) -> list[_Token]:
    if not isinstance(src, str):
        raise StoreStringError("Input must be a string", 0)

    tokens: list[_Token] = []
    i = 0
    n = len(src)

    while i < n:
        c = src[i]
        if c in _WS_CHARS:
            i += 1
            continue

        # Smalltalk comment "..." ("" escapes ")
        if c == '"':
            start = i
            i += 1
            closed = False
            while i < n:
                if src[i] == '"':
                    if i + 1 < n and src[i + 1] == '"':
                        i += 2
                        continue
                    i += 1
                    closed = True
                    break
                i += 1
            if not closed:
                raise StoreStringError("Unterminated comment", start)
            continue

        # Forbidden tokens
        if c in "[]^|{}":
            raise StoreStringError(f"Forbidden token '{c}'", i)
        if c == ":" and i + 1 < n and src[i + 1] == "=":
            raise StoreStringError("Forbidden assignment ':='", i)

        # Punctuation
        if c == "(" or c == ")" or c == ";":
            tokens.append(_Token(c, c, i))
            i += 1
            continue

        # Binary operators -> and @
        if c == "-" and i + 1 < n and src[i + 1] == ">":
            tokens.append(_Token("BINOP", "->", i))
            i += 2
            continue
        if c == "@":
            tokens.append(_Token("BINOP", "@", i))
            i += 1
            continue

        # Character literal $x (single Unicode code point)
        if c == "$":
            if i + 1 >= n:
                raise StoreStringError("Unterminated character literal", i)
            tokens.append(_Token("CHAR", src[i + 1], i))
            i += 2
            continue

        # String literal '...' ('' escapes ')
        if c == "'":
            start = i
            i += 1
            buf: list[str] = []
            closed = False
            while i < n:
                if src[i] == "'":
                    if i + 1 < n and src[i + 1] == "'":
                        buf.append("'")
                        i += 2
                        continue
                    i += 1
                    closed = True
                    break
                buf.append(src[i])
                i += 1
            if not closed:
                raise StoreStringError("Unterminated string literal", start)
            tokens.append(_Token("STRING", "".join(buf), start))
            continue

        # Hash forms: #(...), #[...], #'...', #ident
        if c == "#":
            start = i
            i += 1
            nxt = src[i] if i < n else ""

            if nxt == "(":
                tokens.append(_Token("#(", "#(", start))
                i += 1
                continue

            if nxt == "[":
                i += 1
                byte_vals: list[int] = []
                closed = False
                while i < n:
                    while i < n and src[i] in _WS_CHARS:
                        i += 1
                    if i < n and src[i] == "]":
                        i += 1
                        closed = True
                        break
                    num_start = i
                    while i < n and _is_digit(src[i]):
                        i += 1
                    if i == num_start:
                        raise StoreStringError("Expected byte integer in #[...]", i)
                    val = int(src[num_start:i])
                    if val < 0 or val > 255:
                        raise StoreStringError(
                            f"Byte value {val} out of range 0..255", num_start
                        )
                    byte_vals.append(val)
                if not closed:
                    raise StoreStringError("Unterminated ByteArray #[...]", start)
                tokens.append(_Token("BYTES", bytes(byte_vals), start))
                continue

            if nxt == "'":
                i += 1
                buf = []
                closed = False
                while i < n:
                    if src[i] == "'":
                        if i + 1 < n and src[i + 1] == "'":
                            buf.append("'")
                            i += 2
                            continue
                        i += 1
                        closed = True
                        break
                    buf.append(src[i])
                    i += 1
                if not closed:
                    raise StoreStringError("Unterminated quoted symbol", start)
                tokens.append(_Token("SYMBOL", "".join(buf), start))
                continue

            if i < n and _is_ident_start(nxt):
                s = i
                while i < n and (_is_ident_part(src[i]) or src[i] == ":"):
                    i += 1
                sym = src[s:i]
                if not _IDENT_SYMBOL_RE.match(sym):
                    raise StoreStringError(f"Invalid symbol '#{sym}'", start)
                tokens.append(_Token("SYMBOL", sym, start))
                continue

            raise StoreStringError("Invalid # literal", start)

        # Numbers: decimal integer, radix integer (16rFF), float
        if _is_digit(c) or (c == "-" and i + 1 < n and _is_digit(src[i + 1])):
            start = i
            neg = c == "-"
            if neg:
                i += 1
            d_start = i
            while i < n and _is_digit(src[i]):
                i += 1

            if i < n and src[i] == "r":
                radix = int(src[d_start:i])
                if radix < 2 or radix > 36:
                    raise StoreStringError(f"Invalid radix {radix}", start)
                i += 1
                r_start = i
                while i < n and _is_alnum(src[i]):
                    i += 1
                if i == r_start:
                    raise StoreStringError("Missing radix digits", start)
                try:
                    val = int(src[r_start:i], radix)
                except ValueError:
                    raise StoreStringError("Invalid radix number", start) from None
                tokens.append(_Token("INT", -val if neg else val, start))
                continue

            is_float = False
            if i < n and src[i] == "." and i + 1 < n and _is_digit(src[i + 1]):
                is_float = True
                i += 1
                while i < n and _is_digit(src[i]):
                    i += 1
            if i < n and (src[i] == "e" or src[i] == "E"):
                is_float = True
                i += 1
                if i < n and (src[i] == "+" or src[i] == "-"):
                    i += 1
                e_start = i
                while i < n and _is_digit(src[i]):
                    i += 1
                if i == e_start:
                    raise StoreStringError("Invalid float exponent", start)

            raw = src[start:i]
            if is_float:
                fval = float(raw)
                if not math.isfinite(fval):
                    raise StoreStringError("Non-finite float literal", start)
                tokens.append(_Token("FLOAT", fval, start))
            else:
                tokens.append(_Token("INT", int(raw), start))
            continue

        # Identifiers and keywords
        if _is_ident_start(c):
            start = i
            while i < n and _is_ident_part(src[i]):
                i += 1
            if i < n and src[i] == ":" and not (i + 1 < n and src[i + 1] == "="):
                i += 1
                tokens.append(_Token("KEYWORD", src[start:i], start))
            else:
                word = src[start:i]
                if word == "_":
                    raise StoreStringError("Forbidden assignment '_'", start)
                tokens.append(_Token("IDENT", word, start))
            continue

        raise StoreStringError(f"Unexpected character '{c}'", i)

    tokens.append(_Token("EOF", None, n))
    return tokens


class _Parser:
    def __init__(self, tokens: list[_Token], max_depth: int) -> None:
        self.tokens = tokens
        self.i = 0
        self.depth = 0
        self.max_depth = max_depth

    def _peek(self) -> _Token:
        return self.tokens[self.i]

    def _next(self) -> _Token:
        tok = self.tokens[self.i]
        self.i += 1
        return tok

    def _enter(self) -> None:
        self.depth += 1
        if self.depth > self.max_depth:
            raise StoreStringError(
                f"Maximum nesting depth ({self.max_depth}) exceeded",
                self._peek().pos,
            )

    def _leave(self) -> None:
        self.depth -= 1

    def parse_document(self) -> Any:
        val = self._parse_cascade()
        if self._peek().type != "EOF":
            tok = self._peek()
            label = tok.value if tok.value is not None else tok.type
            raise StoreStringError(f"Unexpected token '{label}'", tok.pos)
        if isinstance(val, _ClassRef):
            raise StoreStringError(
                f"Bare class reference '{val.name}' is not a valid value", 0
            )
        return val

    def _parse_cascade(self) -> Any:
        first = self._parse_keyword_with_receiver()
        result = first.value
        if self._peek().type != ";":
            return result
        if not first.has_message:
            raise StoreStringError(
                "Cascade requires an initial message send", self._peek().pos
            )
        receiver = first.receiver
        while self._peek().type == ";":
            self._next()
            t = self._peek().type
            if t == "KEYWORD":
                selector, args = self._parse_keyword_msg()
                result = self._send_keyword(receiver, selector, args)
            elif t == "BINOP":
                op = self._next()
                rhs = self._parse_unary()
                result = self._send_binary(receiver, op.value, rhs, op.pos)
            elif t == "IDENT":
                sel = self._next()
                result = self._send_unary(receiver, sel.value, sel.pos)
            else:
                raise StoreStringError(
                    "Expected message after cascade ;", self._peek().pos
                )
        return result

    def _parse_keyword_with_receiver(self) -> _EvalResult:
        bin_res = self._parse_binary_with_receiver()
        if self._peek().type == "KEYWORD":
            receiver = bin_res.value
            selector, args = self._parse_keyword_msg()
            return _EvalResult(
                receiver=receiver,
                value=self._send_keyword(receiver, selector, args),
                has_message=True,
            )
        return bin_res

    def _parse_keyword_msg(self) -> tuple[str, list[Any]]:
        parts: list[str] = []
        args: list[Any] = []
        while self._peek().type == "KEYWORD":
            parts.append(self._next().value)
            args.append(self._parse_binary())
        return "".join(parts), args

    def _parse_binary_with_receiver(self) -> _EvalResult:
        un_res = self._parse_unary_with_receiver()
        if self._peek().type != "BINOP":
            return un_res
        receiver = un_res.value
        value = receiver
        while self._peek().type == "BINOP":
            op = self._next()
            rhs = self._parse_unary()
            receiver = value
            value = self._send_binary(receiver, op.value, rhs, op.pos)
        return _EvalResult(receiver=receiver, value=value, has_message=True)

    def _parse_binary(self) -> Any:
        return self._parse_binary_with_receiver().value

    def _parse_unary_with_receiver(self) -> _EvalResult:
        receiver = self._parse_primary()
        value = receiver
        has_message = False
        while self._peek().type == "IDENT":
            sel = self._next()
            receiver = value
            value = self._send_unary(receiver, sel.value, sel.pos)
            has_message = True
        return _EvalResult(receiver=receiver, value=value, has_message=has_message)

    def _parse_unary(self) -> Any:
        return self._parse_unary_with_receiver().value

    def _parse_primary(self) -> Any:
        tok = self._peek()
        t = tok.type
        if t in ("INT", "FLOAT", "STRING", "BYTES"):
            self._next()
            return tok.value
        if t == "CHAR":
            self._next()
            return StoreChar(tok.value)
        if t == "SYMBOL":
            self._next()
            return StoreSymbol(tok.value)
        if t == "#(":
            self._next()
            return self._parse_literal_array()
        if t == "(":
            self._enter()
            self._next()
            val = self._parse_cascade()
            if self._peek().type != ")":
                raise StoreStringError("Expected ')'", self._peek().pos)
            self._next()
            self._leave()
            return val
        if t == "IDENT":
            self._next()
            word: str = tok.value
            if word == "nil":
                return None
            if word == "true":
                return True
            if word == "false":
                return False
            if _is_upper(word[0]):
                return _ClassRef(word)
            raise StoreStringError(f"Unknown identifier '{word}'", tok.pos)

        label = tok.value if tok.value is not None else t
        raise StoreStringError(f"Unexpected token '{label}'", tok.pos)

    def _parse_literal_array(self) -> list[Any]:
        self._enter()
        items: list[Any] = []
        while self._peek().type != ")":
            tok = self._peek()
            t = tok.type
            if t == "EOF":
                raise StoreStringError("Unterminated literal array #(...)", tok.pos)
            if t == "(" or t == "#(":
                self._next()
                items.append(self._parse_literal_array())
            elif t == "IDENT":
                self._next()
                word: str = tok.value
                if word == "nil":
                    items.append(None)
                elif word == "true":
                    items.append(True)
                elif word == "false":
                    items.append(False)
                else:
                    items.append(StoreSymbol(word))
            elif t in ("INT", "FLOAT", "STRING", "BYTES"):
                self._next()
                items.append(tok.value)
            elif t == "CHAR":
                self._next()
                items.append(StoreChar(tok.value))
            elif t == "SYMBOL":
                self._next()
                items.append(StoreSymbol(tok.value))
            else:
                label = tok.value if tok.value is not None else t
                raise StoreStringError(
                    f"Unexpected token '{label}' inside literal array", tok.pos
                )
        self._next()
        self._leave()
        return items

    def _send_unary(self, receiver: Any, selector: str, pos: int) -> Any:
        if selector == "yourself":
            return receiver
        if isinstance(receiver, _ClassRef) and selector == "new":
            if receiver.name in ("Dictionary", "IdentityDictionary"):
                return StoreDict()
            if receiver.name in ("OrderedCollection", "Array"):
                return []
            if receiver.name == "Set":
                return StoreSet()
            return StoreRecord(receiver.name, {})
        raise StoreStringError(f"Disallowed unary message '{selector}'", pos)

    def _send_binary(self, receiver: Any, op: str, rhs: Any, pos: int) -> Any:
        if op == "->":
            return StoreAssociation(receiver, rhs)
        if op == "@":
            return StorePoint(receiver, rhs)
        raise StoreStringError(f"Disallowed binary operator '{op}'", pos)

    def _send_keyword(self, receiver: Any, selector: str, args: list[Any]) -> Any:
        if isinstance(receiver, _ClassRef):
            if receiver.name in ("OrderedCollection", "Array"):
                if _WITH_SELECTOR_RE.match(selector):
                    return list(args)
                raise StoreStringError(
                    f"Disallowed class message '{selector}' on {receiver.name}"
                )
            if receiver.name == "Set":
                if _WITH_SELECTOR_RE.match(selector):
                    return StoreSet(args)
                raise StoreStringError(
                    f"Disallowed class message '{selector}' on {receiver.name}"
                )
            if receiver.name in ("Dictionary", "IdentityDictionary"):
                raise StoreStringError(
                    f"Disallowed class message '{selector}' on {receiver.name}"
                )
            keys = selector.split(":")[:-1]
            fields = {keys[k]: args[k] for k in range(len(keys))}
            return StoreRecord(receiver.name, fields)

        if isinstance(receiver, StoreDict) and selector == "at:put:":
            receiver[args[0]] = args[1]
            return args[1]

        if isinstance(receiver, list):
            if selector == "add:":
                receiver.append(args[0])
                return args[0]
            if selector == "addAll:" and isinstance(
                args[0], (list, tuple, StoreSet, set, frozenset)
            ):
                receiver.extend(args[0])
                return args[0]

        if isinstance(receiver, StoreSet):
            if selector == "add:":
                receiver.add(args[0])
                return args[0]
            if selector == "addAll:" and isinstance(
                args[0], (list, tuple, StoreSet, set, frozenset)
            ):
                for item in args[0]:
                    receiver.add(item)
                return args[0]

        if isinstance(receiver, StoreRecord):
            keys = selector.split(":")[:-1]
            if len(keys) == 1:
                receiver.fields[keys[0]] = args[0]
                return args[0]

        raise StoreStringError(f"Disallowed keyword message '{selector}'")


def parse(input: str, *, max_depth: int = 64) -> Any:
    """Parse a single Safe StoreString expression into Python values."""
    tokens = _tokenize(input)
    return _Parser(tokens, max_depth).parse_document()


def _escape_single_quoted(s: str) -> str:
    return "'" + s.replace("'", "''") + "'"


def _is_pure_literal(v: Any) -> bool:
    if v is None or isinstance(
        v, (bool, int, str, StoreSymbol, StoreChar, bytes, bytearray)
    ):
        return True
    if isinstance(v, float):
        return math.isfinite(v)
    if isinstance(v, (list, tuple)):
        return all(_is_pure_literal(el) for el in v)
    return False


def _stringify_literal_element(v: Any) -> str:
    if isinstance(v, (list, tuple)):
        return "(" + " ".join(_stringify_literal_element(el) for el in v) + ")"
    return stringify(v)


def stringify(v: Any) -> str:
    """Serialize a Python value into canonical Safe StoreString syntax."""
    if v is None:
        return "nil"
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, int):
        return str(v)
    if isinstance(v, float):
        if not math.isfinite(v):
            raise StoreStringError("Non-finite numbers are not supported")
        return repr(v)
    if isinstance(v, str):
        return _escape_single_quoted(v)
    if isinstance(v, StoreChar):
        if len(v.char) != 1:
            raise StoreStringError("StoreChar must contain a single Unicode character")
        return f"${v.char}"
    if isinstance(v, StoreSymbol):
        if _IDENT_SYMBOL_RE.match(v.name):
            return f"#{v.name}"
        return f"#{_escape_single_quoted(v.name)}"
    if isinstance(v, (bytes, bytearray)):
        return "#[" + " ".join(str(b) for b in v) + "]"
    if isinstance(v, StoreAssociation):
        return f"({stringify(v.key)} -> {stringify(v.value)})"
    if isinstance(v, StorePoint):
        return f"({stringify(v.x)} @ {stringify(v.y)})"
    if isinstance(v, (list, tuple)):
        if not v:
            return "#()"
        if _is_pure_literal(v):
            return "#(" + " ".join(_stringify_literal_element(el) for el in v) + ")"
        adds = "; ".join(f"add: {stringify(el)}" for el in v)
        return f"(OrderedCollection new {adds}; yourself)"
    if isinstance(v, (StoreSet, set, frozenset)):
        if not v:
            return "(Set new)"
        adds = "; ".join(f"add: {stringify(el)}" for el in v)
        return f"(Set new {adds}; yourself)"
    if isinstance(v, (StoreDict, Mapping)):
        if not v:
            return "(Dictionary new)"
        puts = "; ".join(f"at: {stringify(k)} put: {stringify(val)}" for k, val in v.items())
        return f"(Dictionary new {puts}; yourself)"
    if isinstance(v, StoreRecord):
        if not _RECORD_CLASS_RE.match(v.class_name) or v.class_name in _BUILTIN_CLASSES:
            raise StoreStringError(f"Invalid StoreRecord class name '{v.class_name}'")
        if not v.fields:
            return f"({v.class_name} new)"
        parts: list[str] = []
        for k, val in v.fields.items():
            if not isinstance(k, str) or not _IDENT_NAME_RE.match(k) or k == "_":
                raise StoreStringError(f"Invalid StoreRecord field name '{k}'")
            parts.append(f"{k}: {stringify(val)}")
        return f"({v.class_name} {' '.join(parts)})"
    raise StoreStringError(f"Unsupported value type: {type(v).__name__}")


def parse_chunks(input: str, *, max_depth: int = 64) -> list[StoreChunk]:
    """Parse a Smalltalk-80 !-delimited chunk stream with optional header chunks."""
    if not isinstance(input, str):
        raise StoreStringError("Input must be a string", 0)

    frames: list[StoreChunk] = []
    i = 0
    n = len(input)
    pending_header: Any = _UNSET

    def read_chunk_body() -> str:
        nonlocal i
        buf: list[str] = []
        while i < n:
            if input[i] == "!":
                if i + 1 < n and input[i + 1] == "!":
                    buf.append("!")
                    i += 2
                    continue
                i += 1
                return "".join(buf)
            buf.append(input[i])
            i += 1
        raise StoreStringError("Truncated chunk: missing terminating !", i)

    while i < n:
        while i < n and input[i] in _WS_CHARS:
            i += 1
        if i >= n:
            break

        if input[i] == "!":
            i += 1
            j = i
            while j < n and input[j] in _WS_CHARS:
                j += 1
            if j >= n:
                break

            header_body = read_chunk_body().strip(_WS_STR)
            if not header_body:
                continue
            pending_header = parse(header_body, max_depth=max_depth)
            continue

        body = read_chunk_body().strip(_WS_STR)
        if not body:
            continue

        header_val = None if pending_header is _UNSET else pending_header
        frames.append(
            StoreChunk(
                value=parse(body, max_depth=max_depth),
                header=header_val,
            )
        )
        pending_header = _UNSET

    if pending_header is not _UNSET:
        raise StoreStringError("Dangling header chunk without payload", i)

    return frames


def _escape_chunk(s: str) -> str:
    return s.replace("!", "!!")


def stringify_chunks(chunks: Iterable[StoreChunk]) -> str:
    """Serialize StoreChunk frames into Smalltalk-80 !-delimited chunk format."""
    parts: list[str] = []
    for chunk in chunks:
        if chunk.header is not None:
            parts.append(f"!{_escape_chunk(stringify(chunk.header))}!\n")
        parts.append(f"{_escape_chunk(stringify(chunk.value))}!\n")
    return "".join(parts)
