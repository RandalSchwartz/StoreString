import 'dart:typed_data';

/// Thrown when StoreString input is malformed or attempts a disallowed operation.
final class StoreStringException implements Exception {
  final String message;
  final int? offset;

  const StoreStringException(this.message, [this.offset]);

  @override
  String toString() => offset == null
      ? 'StoreStringException: $message'
      : 'StoreStringException: $message (at offset $offset)';
}

/// A Smalltalk Symbol (`#foo` or `#'foo bar'`), distinct from a [String].
final class StoreSymbol {
  final String name;
  const StoreSymbol(this.name);

  @override
  bool operator ==(Object other) => other is StoreSymbol && other.name == name;

  @override
  int get hashCode => name.hashCode;

  @override
  String toString() => '#$name';
}

/// A Smalltalk Character literal (`$a`).
final class StoreChar {
  final String char;
  const StoreChar(this.char);

  @override
  bool operator ==(Object other) => other is StoreChar && other.char == char;

  @override
  int get hashCode => char.hashCode;

  @override
  String toString() => '\$$char';
}

/// A Smalltalk Association (`key -> value`).
final class StoreAssociation {
  final Object? key;
  final Object? value;
  const StoreAssociation(this.key, this.value);

  @override
  bool operator ==(Object other) =>
      other is StoreAssociation && other.key == key && other.value == value;

  @override
  int get hashCode => Object.hash(key, value);
}

/// A Smalltalk Point (`x @ y`).
final class StorePoint {
  final Object? x;
  final Object? y;
  const StorePoint(this.x, this.y);

  @override
  bool operator ==(Object other) =>
      other is StorePoint && other.x == x && other.y == y;

  @override
  int get hashCode => Object.hash(x, y);
}

/// A tagged domain record (`ClassName field1: v1 field2: v2`).
final class StoreRecord {
  final String className;
  final Map<String, Object?> fields;

  StoreRecord(this.className, [Map<String, Object?>? fields])
      : fields = fields ?? <String, Object?>{};
}

/// One framed record in a Smalltalk chunk stream (`.st` / `.cs`).
final class StoreChunk {
  final Object? header;
  final Object? value;
  const StoreChunk(this.value, {this.header});
}

final class _ClassRef {
  final String name;
  const _ClassRef(this.name);
}

enum _TokType {
  intLit,
  floatLit,
  stringLit,
  charLit,
  symbolLit,
  bytesLit,
  ident,
  keyword,
  binop,
  lParen,
  rParen,
  hashLParen,
  semi,
  eof,
}

final class _Tok {
  final _TokType type;
  final Object? value;
  final int pos;
  const _Tok(this.type, this.value, this.pos);
}

bool _isIdentStart(int c) =>
    (c >= 0x41 && c <= 0x5A) || (c >= 0x61 && c <= 0x7A) || c == 0x5F;
bool _isIdentPart(int c) => _isIdentStart(c) || (c >= 0x30 && c <= 0x39);
bool _isDigit(int c) => c >= 0x30 && c <= 0x39;
bool _isUpper(int c) => c >= 0x41 && c <= 0x5A;
bool _isSpace(int c) => c == 0x20 || c == 0x09 || c == 0x0D || c == 0x0A;
bool _isAlphaNum(int c) =>
    (c >= 0x30 && c <= 0x39) ||
    (c >= 0x41 && c <= 0x5A) ||
    (c >= 0x61 && c <= 0x7A);

List<_Tok> _tokenize(String src) {
  final tokens = <_Tok>[];
  var i = 0;
  final n = src.length;

  while (i < n) {
    final c = src.codeUnitAt(i);
    if (_isSpace(c)) {
      i++;
      continue;
    }

    // Comment "..." ("" escapes ")
    if (c == 0x22) {
      final start = i++;
      var closed = false;
      while (i < n) {
        if (src.codeUnitAt(i) == 0x22) {
          if (i + 1 < n && src.codeUnitAt(i + 1) == 0x22) {
            i += 2;
            continue;
          }
          i++;
          closed = true;
          break;
        }
        i++;
      }
      if (!closed) {
        throw StoreStringException('Unterminated comment', start);
      }
      continue;
    }

    // Forbidden tokens
    if (c == 0x5B ||
        c == 0x5D ||
        c == 0x5E ||
        c == 0x7C ||
        c == 0x7B ||
        c == 0x7D) {
      throw StoreStringException("Forbidden token '${src[i]}'", i);
    }
    if (c == 0x3A && i + 1 < n && src.codeUnitAt(i + 1) == 0x3D) {
      throw StoreStringException("Forbidden assignment ':='", i);
    }

    if (c == 0x28) {
      tokens.add(_Tok(_TokType.lParen, '(', i++));
      continue;
    }
    if (c == 0x29) {
      tokens.add(_Tok(_TokType.rParen, ')', i++));
      continue;
    }
    if (c == 0x3B) {
      tokens.add(_Tok(_TokType.semi, ';', i++));
      continue;
    }

    // Binary operators -> and @
    if (c == 0x2D && i + 1 < n && src.codeUnitAt(i + 1) == 0x3E) {
      tokens.add(_Tok(_TokType.binop, '->', i));
      i += 2;
      continue;
    }
    if (c == 0x40) {
      tokens.add(_Tok(_TokType.binop, '@', i++));
      continue;
    }

    // Character literal $x
    if (c == 0x24) {
      if (i + 1 >= n) {
        throw StoreStringException('Unterminated character literal', i);
      }
      final ch = String.fromCharCode(
          src.runes.skip(0).isEmpty ? 0 : src.codeUnitAt(i + 1));
      // Handle surrogate pairs cleanly
      final nextUnit = src.codeUnitAt(i + 1);
      if (nextUnit >= 0xD800 && nextUnit <= 0xDBFF && i + 2 < n) {
        tokens.add(_Tok(_TokType.charLit, src.substring(i + 1, i + 3), i));
        i += 3;
      } else {
        tokens.add(_Tok(_TokType.charLit, ch, i));
        i += 2;
      }
      continue;
    }

    // String literal '...'
    if (c == 0x27) {
      final start = i++;
      final buf = StringBuffer();
      var closed = false;
      while (i < n) {
        if (src.codeUnitAt(i) == 0x27) {
          if (i + 1 < n && src.codeUnitAt(i + 1) == 0x27) {
            buf.write("'");
            i += 2;
            continue;
          }
          i++;
          closed = true;
          break;
        }
        buf.writeCharCode(src.codeUnitAt(i++));
      }
      if (!closed) {
        throw StoreStringException('Unterminated string literal', start);
      }
      tokens.add(_Tok(_TokType.stringLit, buf.toString(), start));
      continue;
    }

    // Hash: #(...), #[...], #'...', #ident
    if (c == 0x23) {
      final start = i++;
      if (i < n && src.codeUnitAt(i) == 0x28) {
        tokens.add(_Tok(_TokType.hashLParen, '#(', start));
        i++;
        continue;
      }
      if (i < n && src.codeUnitAt(i) == 0x5B) {
        i++;
        final bytes = <int>[];
        var closed = false;
        while (i < n) {
          while (i < n && _isSpace(src.codeUnitAt(i))) {
            i++;
          }
          if (i < n && src.codeUnitAt(i) == 0x5D) {
            i++;
            closed = true;
            break;
          }
          final numStart = i;
          while (i < n && _isDigit(src.codeUnitAt(i))) {
            i++;
          }
          if (i == numStart) {
            throw StoreStringException('Expected byte integer in #[...]', i);
          }
          final v = int.parse(src.substring(numStart, i));
          if (v < 0 || v > 255) {
            throw StoreStringException(
              'Byte value $v out of range 0..255',
              numStart,
            );
          }
          bytes.add(v);
        }
        if (!closed) {
          throw StoreStringException('Unterminated ByteArray #[...]', start);
        }
        tokens.add(_Tok(_TokType.bytesLit, Uint8List.fromList(bytes), start));
        continue;
      }
      if (i < n && src.codeUnitAt(i) == 0x27) {
        i++;
        final buf = StringBuffer();
        var closed = false;
        while (i < n) {
          if (src.codeUnitAt(i) == 0x27) {
            if (i + 1 < n && src.codeUnitAt(i + 1) == 0x27) {
              buf.write("'");
              i += 2;
              continue;
            }
            i++;
            closed = true;
            break;
          }
          buf.writeCharCode(src.codeUnitAt(i++));
        }
        if (!closed) {
          throw StoreStringException('Unterminated quoted symbol', start);
        }
        tokens.add(_Tok(_TokType.symbolLit, buf.toString(), start));
        continue;
      }
      if (i < n && _isIdentStart(src.codeUnitAt(i))) {
        final s = i;
        while (i < n &&
            (_isIdentPart(src.codeUnitAt(i)) || src.codeUnitAt(i) == 0x3A)) {
          i++;
        }
        final sym = src.substring(s, i);
        if (!_identSymbolRe.hasMatch(sym)) {
          throw StoreStringException("Invalid symbol '#$sym'", start);
        }
        tokens.add(_Tok(_TokType.symbolLit, sym, start));
        continue;
      }
      throw StoreStringException('Invalid # literal', start);
    }

    // Numbers
    if (_isDigit(c) ||
        (c == 0x2D && i + 1 < n && _isDigit(src.codeUnitAt(i + 1)))) {
      final start = i;
      final neg = c == 0x2D;
      if (neg) i++;
      final dStart = i;
      while (i < n && _isDigit(src.codeUnitAt(i))) {
        i++;
      }
      if (i < n && src.codeUnitAt(i) == 0x72) {
        final radix = int.parse(src.substring(dStart, i));
        if (radix < 2 || radix > 36) {
          throw StoreStringException('Invalid radix $radix', start);
        }
        i++;
        final rStart = i;
        while (i < n && _isAlphaNum(src.codeUnitAt(i))) {
          i++;
        }
        if (i == rStart) {
          throw StoreStringException('Missing radix digits', start);
        }
        final val = int.tryParse(src.substring(rStart, i), radix: radix);
        if (val == null) {
          throw StoreStringException('Invalid radix number', start);
        }
        tokens.add(_Tok(_TokType.intLit, neg ? -val : val, start));
        continue;
      }
      var isFloat = false;
      if (i < n &&
          src.codeUnitAt(i) == 0x2E &&
          i + 1 < n &&
          _isDigit(src.codeUnitAt(i + 1))) {
        isFloat = true;
        i++;
        while (i < n && _isDigit(src.codeUnitAt(i))) {
          i++;
        }
      }
      if (i < n && (src.codeUnitAt(i) == 0x65 || src.codeUnitAt(i) == 0x45)) {
        isFloat = true;
        i++;
        if (i < n && (src.codeUnitAt(i) == 0x2B || src.codeUnitAt(i) == 0x2D)) {
          i++;
        }
        final eStart = i;
        while (i < n && _isDigit(src.codeUnitAt(i))) {
          i++;
        }
        if (i == eStart) {
          throw StoreStringException('Invalid float exponent', start);
        }
      }
      final raw = src.substring(start, i);
      tokens.add(
        isFloat
            ? _Tok(_TokType.floatLit, double.parse(raw), start)
            : _Tok(_TokType.intLit, int.parse(raw), start),
      );
      continue;
    }

    // Identifiers and keywords
    if (_isIdentStart(c)) {
      final start = i;
      while (i < n && _isIdentPart(src.codeUnitAt(i))) {
        i++;
      }
      if (i < n &&
          src.codeUnitAt(i) == 0x3A &&
          !(i + 1 < n && src.codeUnitAt(i + 1) == 0x3D)) {
        i++;
        tokens.add(_Tok(_TokType.keyword, src.substring(start, i), start));
      } else {
        final word = src.substring(start, i);
        if (word == '_') {
          throw StoreStringException("Forbidden assignment '_'", start);
        }
        tokens.add(_Tok(_TokType.ident, word, start));
      }
      continue;
    }

    throw StoreStringException("Unexpected character '${src[i]}'", i);
  }

  tokens.add(_Tok(_TokType.eof, null, n));
  return tokens;
}

final class _EvalResult {
  final Object? receiver;
  final Object? value;
  final bool hasMessage;
  const _EvalResult(this.receiver, this.value, this.hasMessage);
}

final class _Parser {
  final List<_Tok> tokens;
  final int maxDepth;
  var i = 0;
  var depth = 0;

  _Parser(this.tokens, this.maxDepth);

  _Tok peek() => tokens[i];
  _Tok next() => tokens[i++];

  void enter() {
    if (++depth > maxDepth) {
      throw StoreStringException(
        'Maximum nesting depth ($maxDepth) exceeded',
        peek().pos,
      );
    }
  }

  void leave() => depth--;

  Object? parseDocument() {
    final val = parseCascade();
    if (peek().type != _TokType.eof) {
      throw StoreStringException(
        "Unexpected token '${peek().value}'",
        peek().pos,
      );
    }
    if (val is _ClassRef) {
      throw StoreStringException(
        "Bare class reference '${val.name}' is not a valid value",
        0,
      );
    }
    return val;
  }

  Object? parseCascade() {
    final first = parseKeywordWithReceiver();
    var result = first.value;
    if (peek().type != _TokType.semi) return result;
    if (!first.hasMessage) {
      throw StoreStringException(
        'Cascade requires an initial message send',
        peek().pos,
      );
    }
    final receiver = first.receiver;
    while (peek().type == _TokType.semi) {
      next();
      switch (peek().type) {
        case _TokType.keyword:
          final (selector, args) = parseKeywordMsg();
          result = sendKeyword(receiver, selector, args);
        case _TokType.binop:
          final op = next();
          final rhs = parseUnary();
          result = sendBinary(receiver, op.value! as String, rhs, op.pos);
        case _TokType.ident:
          final sel = next();
          result = sendUnary(receiver, sel.value! as String, sel.pos);
        default:
          throw StoreStringException(
            'Expected message after cascade ;',
            peek().pos,
          );
      }
    }
    return result;
  }

  _EvalResult parseKeywordWithReceiver() {
    final bin = parseBinaryWithReceiver();
    if (peek().type == _TokType.keyword) {
      final receiver = bin.value;
      final (selector, args) = parseKeywordMsg();
      return _EvalResult(
        receiver,
        sendKeyword(receiver, selector, args),
        true,
      );
    }
    return bin;
  }

  (String, List<Object?>) parseKeywordMsg() {
    final parts = <String>[];
    final args = <Object?>[];
    while (peek().type == _TokType.keyword) {
      parts.add(next().value! as String);
      args.add(parseBinary());
    }
    return (parts.join(), args);
  }

  _EvalResult parseBinaryWithReceiver() {
    final un = parseUnaryWithReceiver();
    if (peek().type != _TokType.binop) return un;
    var receiver = un.value;
    var value = receiver;
    while (peek().type == _TokType.binop) {
      final op = next();
      final rhs = parseUnary();
      receiver = value;
      value = sendBinary(receiver, op.value! as String, rhs, op.pos);
    }
    return _EvalResult(receiver, value, true);
  }

  Object? parseBinary() => parseBinaryWithReceiver().value;

  _EvalResult parseUnaryWithReceiver() {
    var receiver = parsePrimary();
    var value = receiver;
    var hasMessage = false;
    while (peek().type == _TokType.ident) {
      final sel = next();
      receiver = value;
      value = sendUnary(receiver, sel.value! as String, sel.pos);
      hasMessage = true;
    }
    return _EvalResult(receiver, value, hasMessage);
  }

  Object? parseUnary() => parseUnaryWithReceiver().value;

  Object? parsePrimary() {
    final tok = peek();
    switch (tok.type) {
      case _TokType.intLit:
      case _TokType.floatLit:
      case _TokType.stringLit:
      case _TokType.bytesLit:
        next();
        return tok.value;
      case _TokType.charLit:
        next();
        return StoreChar(tok.value! as String);
      case _TokType.symbolLit:
        next();
        return StoreSymbol(tok.value! as String);
      case _TokType.hashLParen:
        next();
        return parseLiteralArray();
      case _TokType.lParen:
        enter();
        next();
        final val = parseCascade();
        if (peek().type != _TokType.rParen) {
          throw StoreStringException("Expected ')'", peek().pos);
        }
        next();
        leave();
        return val;
      case _TokType.ident:
        next();
        final word = tok.value! as String;
        if (word == 'nil') return null;
        if (word == 'true') return true;
        if (word == 'false') return false;
        if (_isUpper(word.codeUnitAt(0))) return _ClassRef(word);
        throw StoreStringException("Unknown identifier '$word'", tok.pos);
      default:
        throw StoreStringException(
          "Unexpected token '${tok.value ?? tok.type}'",
          tok.pos,
        );
    }
  }

  List<Object?> parseLiteralArray() {
    enter();
    final items = <Object?>[];
    while (peek().type != _TokType.rParen) {
      final tok = peek();
      switch (tok.type) {
        case _TokType.eof:
          throw StoreStringException(
            'Unterminated literal array #(...)',
            tok.pos,
          );
        case _TokType.lParen:
        case _TokType.hashLParen:
          next();
          items.add(parseLiteralArray());
        case _TokType.ident:
          next();
          final word = tok.value! as String;
          if (word == 'nil') {
            items.add(null);
          } else if (word == 'true') {
            items.add(true);
          } else if (word == 'false') {
            items.add(false);
          } else {
            items.add(StoreSymbol(word));
          }
        case _TokType.intLit:
        case _TokType.floatLit:
        case _TokType.stringLit:
        case _TokType.bytesLit:
          next();
          items.add(tok.value);
        case _TokType.charLit:
          next();
          items.add(StoreChar(tok.value! as String));
        case _TokType.symbolLit:
          next();
          items.add(StoreSymbol(tok.value! as String));
        default:
          throw StoreStringException(
            "Unexpected token '${tok.value}' inside literal array",
            tok.pos,
          );
      }
    }
    next();
    leave();
    return items;
  }

  Object? sendUnary(Object? receiver, String selector, int pos) {
    if (selector == 'yourself') return receiver;
    if (receiver is _ClassRef && selector == 'new') {
      return switch (receiver.name) {
        'Dictionary' || 'IdentityDictionary' => <Object?, Object?>{},
        'OrderedCollection' || 'Array' => <Object?>[],
        'Set' => <Object?>{},
        _ => StoreRecord(receiver.name),
      };
    }
    throw StoreStringException("Disallowed unary message '$selector'", pos);
  }

  Object? sendBinary(Object? receiver, String op, Object? rhs, int pos) {
    if (op == '->') return StoreAssociation(receiver, rhs);
    if (op == '@') return StorePoint(receiver, rhs);
    throw StoreStringException("Disallowed binary operator '$op'", pos);
  }

  static final _withSelector = RegExp(r'^(?:with:){1,4}$');

  Object? sendKeyword(Object? receiver, String selector, List<Object?> args) {
    if (receiver is _ClassRef) {
      if (receiver.name == 'OrderedCollection' || receiver.name == 'Array') {
        if (_withSelector.hasMatch(selector)) {
          return List<Object?>.of(args);
        }
        throw StoreStringException(
          "Disallowed class message '$selector' on ${receiver.name}",
        );
      }
      if (receiver.name == 'Set') {
        if (_withSelector.hasMatch(selector)) {
          return Set<Object?>.of(args);
        }
        throw StoreStringException(
          "Disallowed class message '$selector' on ${receiver.name}",
        );
      }
      if (receiver.name == 'Dictionary' ||
          receiver.name == 'IdentityDictionary') {
        throw StoreStringException(
          "Disallowed class message '$selector' on ${receiver.name}",
        );
      }
      final keys = selector.split(':')..removeLast();
      final fields = <String, Object?>{};
      for (var k = 0; k < keys.length; k++) {
        fields[keys[k]] = args[k];
      }
      return StoreRecord(receiver.name, fields);
    }
    if (receiver is Map<Object?, Object?> && selector == 'at:put:') {
      receiver[args[0]] = args[1];
      return args[1];
    }
    if (receiver is List<Object?>) {
      if (selector == 'add:') {
        receiver.add(args[0]);
        return args[0];
      }
      if (selector == 'addAll:' && args[0] is Iterable<Object?>) {
        receiver.addAll(args[0]! as Iterable<Object?>);
        return args[0];
      }
    }
    if (receiver is Set<Object?>) {
      if (selector == 'add:') {
        receiver.add(args[0]);
        return args[0];
      }
      if (selector == 'addAll:' && args[0] is Iterable<Object?>) {
        receiver.addAll(args[0]! as Iterable<Object?>);
        return args[0];
      }
    }
    if (receiver is StoreRecord) {
      final keys = selector.split(':')..removeLast();
      if (keys.length == 1) {
        receiver.fields[keys[0]] = args[0];
        return args[0];
      }
    }
    throw StoreStringException("Disallowed keyword message '$selector'");
  }
}

/// Parses a single Safe StoreString expression into native Dart values.
Object? parseStoreString(String input, {int maxDepth = 64}) {
  final tokens = _tokenize(input);
  return _Parser(tokens, maxDepth).parseDocument();
}

String _escapeSingleQuoted(String s) => "'${s.replaceAll("'", "''")}'";

bool _isPureLiteral(Object? v) {
  if (v == null ||
      v is bool ||
      v is int ||
      v is double ||
      v is String ||
      v is StoreSymbol ||
      v is StoreChar ||
      v is Uint8List) {
    return true;
  }
  if (v is List<Object?>) return v.every(_isPureLiteral);
  return false;
}

String _stringifyLiteralElement(Object? v) {
  if (v is List<Object?>) {
    return '(${v.map(_stringifyLiteralElement).join(' ')})';
  }
  return stringifyStoreString(v);
}

final _identSymbolRe =
    RegExp(r'^(?:[A-Za-z_][A-Za-z0-9_]*|(?:[A-Za-z_][A-Za-z0-9_]*:)+)$');

/// Serializes a native Dart value into canonical Safe StoreString syntax.
String stringifyStoreString(Object? v) {
  if (v == null) return 'nil';
  if (v is bool) return v ? 'true' : 'false';
  if (v is int) return v.toString();
  if (v is double) {
    if (!v.isFinite) {
      throw const StoreStringException('Non-finite numbers are not supported');
    }
    return v.toString();
  }
  if (v is String) return _escapeSingleQuoted(v);
  if (v is StoreChar) return '\$${v.char}';
  if (v is StoreSymbol) {
    return _identSymbolRe.hasMatch(v.name)
        ? '#${v.name}'
        : '#${_escapeSingleQuoted(v.name)}';
  }
  if (v is Uint8List) return '#[${v.join(' ')}]';
  if (v is StoreAssociation) {
    return '(${stringifyStoreString(v.key)} -> ${stringifyStoreString(v.value)})';
  }
  if (v is StorePoint) {
    return '(${stringifyStoreString(v.x)} @ ${stringifyStoreString(v.y)})';
  }
  if (v is List<Object?>) {
    if (v.isEmpty) return '#()';
    if (_isPureLiteral(v)) {
      return '#(${v.map(_stringifyLiteralElement).join(' ')})';
    }
    final adds = v.map((el) => 'add: ${stringifyStoreString(el)}').join('; ');
    return '(OrderedCollection new $adds; yourself)';
  }
  if (v is Set<Object?>) {
    if (v.isEmpty) return '(Set new)';
    final adds = v.map((el) => 'add: ${stringifyStoreString(el)}').join('; ');
    return '(Set new $adds; yourself)';
  }
  if (v is Map<Object?, Object?>) {
    if (v.isEmpty) return '(Dictionary new)';
    final puts = v.entries
        .map(
          (e) =>
              'at: ${stringifyStoreString(e.key)} put: ${stringifyStoreString(e.value)}',
        )
        .join('; ');
    return '(Dictionary new $puts; yourself)';
  }
  if (v is StoreRecord) {
    if (v.fields.isEmpty) return '(${v.className} new)';
    final kvs = v.fields.entries
        .map((e) => '${e.key}: ${stringifyStoreString(e.value)}')
        .join(' ');
    return '(${v.className} $kvs)';
  }
  throw StoreStringException('Unsupported value type: ${v.runtimeType}');
}

/// Parses a Smalltalk-80 `!`-delimited chunk stream with optional header chunks.
List<StoreChunk> parseStoreStringChunks(String input, {int maxDepth = 64}) {
  final frames = <StoreChunk>[];
  var i = 0;
  final n = input.length;
  Object? pendingHeader;

  String readChunkBody() {
    final buf = StringBuffer();
    while (i < n) {
      if (input.codeUnitAt(i) == 0x21) {
        if (i + 1 < n && input.codeUnitAt(i + 1) == 0x21) {
          buf.write('!');
          i += 2;
          continue;
        }
        i++;
        return buf.toString();
      }
      buf.writeCharCode(input.codeUnitAt(i++));
    }
    throw StoreStringException('Truncated chunk: missing terminating !', i);
  }

  while (i < n) {
    while (i < n && _isSpace(input.codeUnitAt(i))) {
      i++;
    }
    if (i >= n) break;
    if (input.codeUnitAt(i) == 0x21) {
      i++;
      var j = i;
      while (j < n && _isSpace(input.codeUnitAt(j))) {
        j++;
      }
      if (j >= n) break;
      final headerBody = readChunkBody().trim();
      if (headerBody.isEmpty) continue;
      pendingHeader = parseStoreString(headerBody, maxDepth: maxDepth);
      continue;
    }
    final body = readChunkBody().trim();
    if (body.isEmpty) continue;
    frames.add(
      StoreChunk(
        parseStoreString(body, maxDepth: maxDepth),
        header: pendingHeader,
      ),
    );
    pendingHeader = null;
  }

  if (pendingHeader != null) {
    throw StoreStringException('Dangling header chunk without payload', i);
  }
  return frames;
}

String _escapeChunk(String s) => s.replaceAll('!', '!!');

/// Serializes a list of [StoreChunk] frames into Smalltalk-80 chunk format.
String stringifyStoreStringChunks(List<StoreChunk> chunks) {
  final buf = StringBuffer();
  for (final chunk in chunks) {
    if (chunk.header != null) {
      buf.write('!${_escapeChunk(stringifyStoreString(chunk.header))}!\n');
    }
    buf.write('${_escapeChunk(stringifyStoreString(chunk.value))}!\n');
  }
  return buf.toString();
}
