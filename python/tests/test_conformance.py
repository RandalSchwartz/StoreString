from __future__ import annotations

import json
from pathlib import Path
import sys
from typing import Any
import unittest

PYTHON_ROOT = Path(__file__).resolve().parents[1]
if str(PYTHON_ROOT) not in sys.path:
    sys.path.insert(0, str(PYTHON_ROOT))

from storestring import (  # noqa: E402
    StoreAssociation,
    StoreChar,
    StoreDict,
    StorePoint,
    StoreRecord,
    StoreSet,
    StoreStringError,
    StoreSymbol,
    parse,
    parse_chunks,
    stringify,
    stringify_chunks,
)

CONFORMANCE_DIR = PYTHON_ROOT.parent / "conformance"


def to_tagged(v: Any) -> dict[str, Any]:
    if v is None:
        return {"type": "nil"}
    if isinstance(v, bool):
        return {"type": "bool", "value": v}
    if isinstance(v, int):
        return {"type": "int", "value": v}
    if isinstance(v, float):
        return {"type": "float", "value": v}
    if isinstance(v, str):
        return {"type": "string", "value": v}
    if isinstance(v, StoreChar):
        return {"type": "char", "value": v.char}
    if isinstance(v, StoreSymbol):
        return {"type": "symbol", "value": v.name}
    if isinstance(v, (bytes, bytearray)):
        return {"type": "bytes", "value": list(v)}
    if isinstance(v, StoreAssociation):
        return {"type": "assoc", "key": to_tagged(v.key), "value": to_tagged(v.value)}
    if isinstance(v, StorePoint):
        return {"type": "point", "x": to_tagged(v.x), "y": to_tagged(v.y)}
    if isinstance(v, list):
        return {"type": "array", "value": [to_tagged(el) for el in v]}
    if isinstance(v, StoreSet):
        return {"type": "set", "value": [to_tagged(el) for el in v]}
    if isinstance(v, StoreDict):
        return {
            "type": "dict",
            "entries": [[to_tagged(k), to_tagged(val)] for k, val in v.items()],
        }
    if isinstance(v, StoreRecord):
        return {
            "type": "record",
            "class": v.class_name,
            "fields": {k: to_tagged(val) for k, val in v.fields.items()},
        }
    raise TypeError(f"Unexpected value: {v!r}")


class ConformanceTests(unittest.TestCase):
    def test_chunks_rejects_truncated_trailing_chunk(self) -> None:
        with self.assertRaises(StoreStringError):
            parse_chunks("#(1 2)! Dictionary new at: #a put: 1")


def _register_cases() -> None:
    valid_cases = json.loads((CONFORMANCE_DIR / "valid.json").read_text(encoding="utf-8"))
    for tc in valid_cases:

        def _make_valid(case: dict[str, Any]) -> Any:
            def _test(self: ConformanceTests) -> None:
                parsed = parse(case["input"])
                tagged = to_tagged(parsed)
                self.assertEqual(tagged, case["expected"])

                encoded = stringify(parsed)
                reparsed = parse(encoded)
                self.assertEqual(to_tagged(reparsed), tagged)

            return _test

        setattr(ConformanceTests, f"test_valid_{tc['name']}", _make_valid(tc))

    invalid_cases = json.loads(
        (CONFORMANCE_DIR / "invalid.json").read_text(encoding="utf-8")
    )
    for tc in invalid_cases:

        def _make_invalid(case: dict[str, Any]) -> Any:
            def _test(self: ConformanceTests) -> None:
                with self.assertRaises(StoreStringError):
                    parse(case["input"])

            return _test

        setattr(ConformanceTests, f"test_invalid_{tc['name']}", _make_invalid(tc))

    chunk_cases = json.loads(
        (CONFORMANCE_DIR / "chunks.json").read_text(encoding="utf-8")
    )
    for tc in chunk_cases:

        def _make_chunk(case: dict[str, Any]) -> Any:
            def _test(self: ConformanceTests) -> None:
                frames = parse_chunks(case["input"])
                actual = [
                    {
                        "header": None if f.header is None else to_tagged(f.header),
                        "value": to_tagged(f.value),
                    }
                    for f in frames
                ]
                self.assertEqual(actual, case["expected"])

                encoded = stringify_chunks(frames)
                reparsed = [
                    {
                        "header": None if f.header is None else to_tagged(f.header),
                        "value": to_tagged(f.value),
                    }
                    for f in parse_chunks(encoded)
                ]
                self.assertEqual(reparsed, actual)

            return _test

        setattr(ConformanceTests, f"test_chunks_{tc['name']}", _make_chunk(tc))


_register_cases()


if __name__ == "__main__":
    unittest.main()
