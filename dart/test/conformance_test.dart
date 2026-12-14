import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:storestring/storestring.dart';
import 'package:test/test.dart';

Map<String, Object?> toTagged(Object? v) {
  if (v == null) return {'type': 'nil'};
  if (v is bool) return {'type': 'bool', 'value': v};
  if (v is int) return {'type': 'int', 'value': v};
  if (v is double) return {'type': 'float', 'value': v};
  if (v is String) return {'type': 'string', 'value': v};
  if (v is StoreChar) return {'type': 'char', 'value': v.char};
  if (v is StoreSymbol) return {'type': 'symbol', 'value': v.name};
  if (v is Uint8List) return {'type': 'bytes', 'value': v.toList()};
  if (v is StoreAssociation) {
    return {
      'type': 'assoc',
      'key': toTagged(v.key),
      'value': toTagged(v.value)
    };
  }
  if (v is StorePoint) {
    return {'type': 'point', 'x': toTagged(v.x), 'y': toTagged(v.y)};
  }
  if (v is List<Object?>) {
    return {'type': 'array', 'value': v.map(toTagged).toList()};
  }
  if (v is Set<Object?>) {
    return {'type': 'set', 'value': v.map(toTagged).toList()};
  }
  if (v is Map<Object?, Object?>) {
    return {
      'type': 'dict',
      'entries':
          v.entries.map((e) => [toTagged(e.key), toTagged(e.value)]).toList(),
    };
  }
  if (v is StoreRecord) {
    return {
      'type': 'record',
      'class': v.className,
      'fields': v.fields.map((k, val) => MapEntry(k, toTagged(val))),
    };
  }
  throw StateError('Unexpected value: $v (${v.runtimeType})');
}

void main() {
  final conformanceDir = Directory('../conformance');

  final validCases = (jsonDecode(
    File('${conformanceDir.path}/valid.json').readAsStringSync(),
  ) as List<Object?>)
      .cast<Map<String, Object?>>();

  for (final tc in validCases) {
    test('valid: ${tc['name']}', () {
      final parsed = parseStoreString(tc['input']! as String);
      final tagged = toTagged(parsed);
      expect(tagged, equals(tc['expected']));

      final encoded = stringifyStoreString(parsed);
      final reparsed = parseStoreString(encoded);
      expect(toTagged(reparsed), equals(tagged));
    });
  }

  final invalidCases = (jsonDecode(
    File('${conformanceDir.path}/invalid.json').readAsStringSync(),
  ) as List<Object?>)
      .cast<Map<String, Object?>>();

  for (final tc in invalidCases) {
    test('invalid: ${tc['name']}', () {
      expect(
        () => parseStoreString(tc['input']! as String),
        throwsA(isA<StoreStringException>()),
      );
    });
  }

  final chunkCases = (jsonDecode(
    File('${conformanceDir.path}/chunks.json').readAsStringSync(),
  ) as List<Object?>)
      .cast<Map<String, Object?>>();

  for (final tc in chunkCases) {
    test('chunks: ${tc['name']}', () {
      final frames = parseStoreStringChunks(tc['input']! as String);
      final actual = frames
          .map(
            (f) => {
              'header': f.header == null ? null : toTagged(f.header),
              'value': toTagged(f.value),
            },
          )
          .toList();
      expect(actual, equals(tc['expected']));

      final encoded = stringifyStoreStringChunks(frames);
      final reparsed = parseStoreStringChunks(encoded)
          .map(
            (f) => {
              'header': f.header == null ? null : toTagged(f.header),
              'value': toTagged(f.value),
            },
          )
          .toList();
      expect(reparsed, equals(actual));
    });
  }

  test('chunks: rejects truncated trailing chunk', () {
    expect(
      () => parseStoreStringChunks('#(1 2)! Dictionary new at: #a put: 1'),
      throwsA(isA<StoreStringException>()),
    );
  });
}
