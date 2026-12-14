export class StoreStringError extends Error {
  constructor(message, pos = null) {
    super(pos === null ? message : `${message} (at offset ${pos})`);
    this.name = 'StoreStringError';
    this.pos = pos;
  }
}

export class StoreSymbol {
  constructor(name) { this.name = String(name); }
  toString() { return `#${this.name}`; }
}

export class StoreChar {
  constructor(char) { this.char = String(char); }
  toString() { return `$${this.char}`; }
}

export class StoreAssociation {
  constructor(key, value) { this.key = key; this.value = value; }
}

export class StorePoint {
  constructor(x, y) { this.x = x; this.y = y; }
}

export class StoreRecord {
  constructor(className, fields = {}) {
    this.className = className;
    this.fields = fields;
  }
}

export class StoreChunk {
  constructor(value, header = null) {
    this.header = header;
    this.value = value;
  }
}

class ClassRef {
  constructor(name) { this.name = name; }
}

const isIdentStart = (c) => (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || c === '_';
const isIdentPart = (c) => isIdentStart(c) || (c >= '0' && c <= '9');
const isDigit = (c) => c >= '0' && c <= '9';
const isUpper = (c) => c >= 'A' && c <= 'Z';

const IDENT_SYMBOL_RE = /^(?:[A-Za-z_][A-Za-z0-9_]*|(?:[A-Za-z_][A-Za-z0-9_]*:)+)$/;
const WITH_SELECTOR_RE = /^(?:with:){1,4}$/;

function tokenize(src) {
  const tokens = [];
  let i = 0;
  const n = src.length;

  while (i < n) {
    const c = src[i];
    if (c === ' ' || c === '\t' || c === '\r' || c === '\n') { i++; continue; }

    // Smalltalk comment "..." ("" escapes ")
    if (c === '"') {
      const start = i++;
      while (i < n) {
        if (src[i] === '"') {
          if (src[i + 1] === '"') { i += 2; continue; }
          i++;
          break;
        }
        i++;
      }
      if (src[i - 1] !== '"' || i - 1 === start) {
        throw new StoreStringError('Unterminated comment', start);
      }
      continue;
    }

    // Forbidden tokens
    if (c === '[' || c === ']' || c === '^' || c === '|' || c === '{' || c === '}') {
      throw new StoreStringError(`Forbidden token '${c}'`, i);
    }
    if (c === ':' && src[i + 1] === '=') {
      throw new StoreStringError("Forbidden assignment ':='", i);
    }

    // Punctuation
    if (c === '(' || c === ')' || c === ';') {
      tokens.push({ type: c, value: c, pos: i++ });
      continue;
    }

    // Binary operators -> and @
    if (c === '-' && src[i + 1] === '>') {
      tokens.push({ type: 'BINOP', value: '->', pos: i });
      i += 2;
      continue;
    }
    if (c === '@') {
      tokens.push({ type: 'BINOP', value: '@', pos: i++ });
      continue;
    }

    // Character literal $x
    if (c === '$') {
      if (i + 1 >= n) throw new StoreStringError('Unterminated character literal', i);
      const cp = src.codePointAt(i + 1);
      const ch = String.fromCodePoint(cp);
      tokens.push({ type: 'CHAR', value: ch, pos: i });
      i += 1 + ch.length;
      continue;
    }

    // String literal '...' ('' escapes ')
    if (c === "'") {
      const start = i++;
      let out = '';
      let closed = false;
      while (i < n) {
        if (src[i] === "'") {
          if (src[i + 1] === "'") { out += "'"; i += 2; continue; }
          i++;
          closed = true;
          break;
        }
        out += src[i++];
      }
      if (!closed) throw new StoreStringError('Unterminated string literal', start);
      tokens.push({ type: 'STRING', value: out, pos: start });
      continue;
    }

    // Hash: #(...), #[...], #'...', #ident
    if (c === '#') {
      const start = i++;
      if (src[i] === '(') { tokens.push({ type: '#(', value: '#(', pos: start }); i++; continue; }
      if (src[i] === '[') {
        i++;
        const bytes = [];
        let closed = false;
        while (i < n) {
          while (i < n && /\s/.test(src[i])) i++;
          if (src[i] === ']') { i++; closed = true; break; }
          const numStart = i;
          while (i < n && isDigit(src[i])) i++;
          if (i === numStart) throw new StoreStringError('Expected byte integer in #[...]', i);
          const v = Number.parseInt(src.slice(numStart, i), 10);
          if (v < 0 || v > 255) throw new StoreStringError(`Byte value ${v} out of range 0..255`, numStart);
          bytes.push(v);
        }
        if (!closed) throw new StoreStringError('Unterminated ByteArray #[...]', start);
        tokens.push({ type: 'BYTES', value: new Uint8Array(bytes), pos: start });
        continue;
      }
      if (src[i] === "'") {
        i++;
        let out = '';
        let closed = false;
        while (i < n) {
          if (src[i] === "'") {
            if (src[i + 1] === "'") { out += "'"; i += 2; continue; }
            i++;
            closed = true;
            break;
          }
          out += src[i++];
        }
        if (!closed) throw new StoreStringError('Unterminated quoted symbol', start);
        tokens.push({ type: 'SYMBOL', value: out, pos: start });
        continue;
      }
      if (i < n && isIdentStart(src[i])) {
        const s = i;
        while (i < n && (isIdentPart(src[i]) || src[i] === ':')) i++;
        const sym = src.slice(s, i);
        if (!IDENT_SYMBOL_RE.test(sym)) {
          throw new StoreStringError(`Invalid symbol '#${sym}'`, start);
        }
        tokens.push({ type: 'SYMBOL', value: sym, pos: start });
        continue;
      }
      throw new StoreStringError('Invalid # literal', start);
    }

    // Numbers: decimal int, radix int (16rFF), float
    if (isDigit(c) || (c === '-' && i + 1 < n && isDigit(src[i + 1]))) {
      const start = i;
      const neg = c === '-';
      if (neg) i++;
      const dStart = i;
      while (i < n && isDigit(src[i])) i++;
      if (src[i] === 'r') {
        const radix = Number.parseInt(src.slice(dStart, i), 10);
        if (radix < 2 || radix > 36) throw new StoreStringError(`Invalid radix ${radix}`, start);
        i++;
        const rStart = i;
        while (i < n && /[0-9A-Za-z]/.test(src[i])) i++;
        if (i === rStart) throw new StoreStringError('Missing radix digits', start);
        const val = Number.parseInt(src.slice(rStart, i), radix);
        if (Number.isNaN(val)) throw new StoreStringError('Invalid radix number', start);
        tokens.push({ type: 'INT', value: neg ? -val : val, pos: start });
        continue;
      }
      let isFloat = false;
      if (src[i] === '.' && i + 1 < n && isDigit(src[i + 1])) {
        isFloat = true;
        i++;
        while (i < n && isDigit(src[i])) i++;
      }
      if (src[i] === 'e' || src[i] === 'E') {
        isFloat = true;
        i++;
        if (src[i] === '+' || src[i] === '-') i++;
        const eStart = i;
        while (i < n && isDigit(src[i])) i++;
        if (i === eStart) throw new StoreStringError('Invalid float exponent', start);
      }
      const raw = src.slice(start, i);
      tokens.push({ type: isFloat ? 'FLOAT' : 'INT', value: isFloat ? Number.parseFloat(raw) : Number.parseInt(raw, 10), pos: start });
      continue;
    }

    // Identifiers and keywords
    if (isIdentStart(c)) {
      const start = i;
      while (i < n && isIdentPart(src[i])) i++;
      if (src[i] === ':' && src[i + 1] !== '=') {
        i++;
        tokens.push({ type: 'KEYWORD', value: src.slice(start, i), pos: start });
      } else {
        const word = src.slice(start, i);
        if (word === '_') throw new StoreStringError("Forbidden assignment '_'", start);
        tokens.push({ type: 'IDENT', value: word, pos: start });
      }
      continue;
    }

    throw new StoreStringError(`Unexpected character '${c}'`, i);
  }

  tokens.push({ type: 'EOF', value: null, pos: n });
  return tokens;
}

class Parser {
  constructor(tokens, maxDepth) {
    this.tokens = tokens;
    this.i = 0;
    this.depth = 0;
    this.maxDepth = maxDepth;
  }

  peek() { return this.tokens[this.i]; }
  next() { return this.tokens[this.i++]; }

  enter() {
    if (++this.depth > this.maxDepth) {
      throw new StoreStringError(`Maximum nesting depth (${this.maxDepth}) exceeded`, this.peek().pos);
    }
  }
  leave() { this.depth--; }

  parseDocument() {
    const val = this.parseCascade();
    if (this.peek().type !== 'EOF') {
      throw new StoreStringError(`Unexpected token '${this.peek().value}'`, this.peek().pos);
    }
    if (val instanceof ClassRef) {
      throw new StoreStringError(`Bare class reference '${val.name}' is not a valid value`, 0);
    }
    return val;
  }

  parseCascade() {
    const first = this.parseKeywordWithReceiver();
    let result = first.value;
    if (this.peek().type !== ';') return result;
    if (!first.hasMessage) {
      throw new StoreStringError('Cascade requires an initial message send', this.peek().pos);
    }
    const receiver = first.receiver;
    while (this.peek().type === ';') {
      this.next();
      if (this.peek().type === 'KEYWORD') {
        const { selector, args } = this.parseKeywordMsg();
        result = this.sendKeyword(receiver, selector, args);
      } else if (this.peek().type === 'BINOP') {
        const op = this.next();
        const rhs = this.parseUnary();
        result = this.sendBinary(receiver, op.value, rhs, op.pos);
      } else if (this.peek().type === 'IDENT') {
        const sel = this.next();
        result = this.sendUnary(receiver, sel.value, sel.pos);
      } else {
        throw new StoreStringError('Expected message after cascade ;', this.peek().pos);
      }
    }
    return result;
  }

  parseKeywordWithReceiver() {
    const bin = this.parseBinaryWithReceiver();
    if (this.peek().type === 'KEYWORD') {
      const receiver = bin.value;
      const { selector, args } = this.parseKeywordMsg();
      return { receiver, value: this.sendKeyword(receiver, selector, args), hasMessage: true };
    }
    return bin;
  }

  parseKeyword() {
    return this.parseKeywordWithReceiver().value;
  }

  parseKeywordMsg() {
    const parts = [];
    const args = [];
    while (this.peek().type === 'KEYWORD') {
      parts.push(this.next().value);
      args.push(this.parseBinary());
    }
    return { selector: parts.join(''), args };
  }

  parseBinaryWithReceiver() {
    const un = this.parseUnaryWithReceiver();
    if (this.peek().type !== 'BINOP') return un;
    let receiver = un.value;
    let value = receiver;
    while (this.peek().type === 'BINOP') {
      const op = this.next();
      const rhs = this.parseUnary();
      receiver = value;
      value = this.sendBinary(receiver, op.value, rhs, op.pos);
    }
    return { receiver, value, hasMessage: true };
  }

  parseBinary() {
    return this.parseBinaryWithReceiver().value;
  }

  parseUnaryWithReceiver() {
    let receiver = this.parsePrimary();
    let value = receiver;
    let hasMessage = false;
    while (this.peek().type === 'IDENT') {
      const sel = this.next();
      receiver = value;
      value = this.sendUnary(receiver, sel.value, sel.pos);
      hasMessage = true;
    }
    return { receiver, value, hasMessage };
  }

  parseUnary() {
    return this.parseUnaryWithReceiver().value;
  }

  parsePrimary() {
    const tok = this.peek();
    switch (tok.type) {
      case 'INT': case 'FLOAT': case 'STRING': case 'BYTES':
        this.next();
        return tok.value;
      case 'CHAR':
        this.next();
        return new StoreChar(tok.value);
      case 'SYMBOL':
        this.next();
        return new StoreSymbol(tok.value);
      case '#(':
        this.next();
        return this.parseLiteralArray();
      case '(': {
        this.enter();
        this.next();
        const val = this.parseCascade();
        if (this.peek().type !== ')') {
          throw new StoreStringError("Expected ')'", this.peek().pos);
        }
        this.next();
        this.leave();
        return val;
      }
      case 'IDENT':
        this.next();
        if (tok.value === 'nil') return null;
        if (tok.value === 'true') return true;
        if (tok.value === 'false') return false;
        if (isUpper(tok.value[0])) return new ClassRef(tok.value);
        throw new StoreStringError(`Unknown identifier '${tok.value}'`, tok.pos);
      default:
        throw new StoreStringError(`Unexpected token '${tok.value ?? tok.type}'`, tok.pos);
    }
  }

  parseLiteralArray() {
    this.enter();
    const items = [];
    while (this.peek().type !== ')') {
      const tok = this.peek();
      if (tok.type === 'EOF') throw new StoreStringError('Unterminated literal array #(...)', tok.pos);
      if (tok.type === '(' || tok.type === '#(') {
        this.next();
        items.push(this.parseLiteralArray());
      } else if (tok.type === 'IDENT') {
        this.next();
        if (tok.value === 'nil') items.push(null);
        else if (tok.value === 'true') items.push(true);
        else if (tok.value === 'false') items.push(false);
        else items.push(new StoreSymbol(tok.value));
      } else if (tok.type === 'INT' || tok.type === 'FLOAT' || tok.type === 'STRING' || tok.type === 'BYTES') {
        this.next();
        items.push(tok.value);
      } else if (tok.type === 'CHAR') {
        this.next();
        items.push(new StoreChar(tok.value));
      } else if (tok.type === 'SYMBOL') {
        this.next();
        items.push(new StoreSymbol(tok.value));
      } else {
        throw new StoreStringError(`Unexpected token '${tok.value}' inside literal array`, tok.pos);
      }
    }
    this.next();
    this.leave();
    return items;
  }

  sendUnary(receiver, selector, pos) {
    if (selector === 'yourself') return receiver;
    if (receiver instanceof ClassRef && selector === 'new') {
      if (receiver.name === 'Dictionary' || receiver.name === 'IdentityDictionary') return new Map();
      if (receiver.name === 'OrderedCollection' || receiver.name === 'Array') return [];
      if (receiver.name === 'Set') return new Set();
      return new StoreRecord(receiver.name, {});
    }
    throw new StoreStringError(`Disallowed unary message '${selector}'`, pos);
  }

  sendBinary(receiver, op, rhs, pos) {
    if (op === '->') return new StoreAssociation(receiver, rhs);
    if (op === '@') return new StorePoint(receiver, rhs);
    throw new StoreStringError(`Disallowed binary operator '${op}'`, pos);
  }

  sendKeyword(receiver, selector, args) {
    if (receiver instanceof ClassRef) {
      if (receiver.name === 'OrderedCollection' || receiver.name === 'Array') {
        if (WITH_SELECTOR_RE.test(selector)) return [...args];
        throw new StoreStringError(`Disallowed class message '${selector}' on ${receiver.name}`);
      }
      if (receiver.name === 'Set') {
        if (WITH_SELECTOR_RE.test(selector)) return new Set(args);
        throw new StoreStringError(`Disallowed class message '${selector}' on ${receiver.name}`);
      }
      if (receiver.name === 'Dictionary' || receiver.name === 'IdentityDictionary') {
        throw new StoreStringError(`Disallowed class message '${selector}' on ${receiver.name}`);
      }
      const keys = selector.split(':').slice(0, -1);
      const fields = {};
      for (let k = 0; k < keys.length; k++) fields[keys[k]] = args[k];
      return new StoreRecord(receiver.name, fields);
    }
    if (receiver instanceof Map && selector === 'at:put:') {
      receiver.set(args[0], args[1]);
      return args[1];
    }
    if (Array.isArray(receiver)) {
      if (selector === 'add:') { receiver.push(args[0]); return args[0]; }
      if (selector === 'addAll:' && Array.isArray(args[0])) { receiver.push(...args[0]); return args[0]; }
    }
    if (receiver instanceof Set) {
      if (selector === 'add:') { receiver.add(args[0]); return args[0]; }
      if (selector === 'addAll:' && (Array.isArray(args[0]) || args[0] instanceof Set)) {
        for (const v of args[0]) receiver.add(v);
        return args[0];
      }
    }
    if (receiver instanceof StoreRecord) {
      const keys = selector.split(':').slice(0, -1);
      if (keys.length === 1) {
        receiver.fields[keys[0]] = args[0];
        return args[0];
      }
    }
    throw new StoreStringError(`Disallowed keyword message '${selector}'`);
  }
}

export function parse(input, { maxDepth = 64 } = {}) {
  const tokens = tokenize(input);
  return new Parser(tokens, maxDepth).parseDocument();
}

function escapeSingleQuoted(s) {
  return `'${s.replaceAll("'", "''")}'`;
}

function isPureLiteral(v) {
  if (v === null || typeof v === 'boolean' || typeof v === 'number' || typeof v === 'string') return true;
  if (v instanceof StoreSymbol || v instanceof StoreChar || v instanceof Uint8Array) return true;
  if (Array.isArray(v)) return v.every(isPureLiteral);
  return false;
}

function stringifyLiteralElement(v) {
  if (Array.isArray(v)) return `(${v.map(stringifyLiteralElement).join(' ')})`;
  return stringify(v);
}

export function stringify(v) {
  if (v === null || v === undefined) return 'nil';
  if (typeof v === 'boolean') return v ? 'true' : 'false';
  if (typeof v === 'number') {
    if (!Number.isFinite(v)) throw new StoreStringError('Non-finite numbers are not supported');
    return String(v);
  }
  if (typeof v === 'string') return escapeSingleQuoted(v);
  if (v instanceof StoreChar) return `$${v.char}`;
  if (v instanceof StoreSymbol) {
    return IDENT_SYMBOL_RE.test(v.name) ? `#${v.name}` : `#${escapeSingleQuoted(v.name)}`;
  }
  if (v instanceof Uint8Array) return `#[${Array.from(v).join(' ')}]`;
  if (v instanceof StoreAssociation) return `(${stringify(v.key)} -> ${stringify(v.value)})`;
  if (v instanceof StorePoint) return `(${stringify(v.x)} @ ${stringify(v.y)})`;
  if (Array.isArray(v)) {
    if (v.length === 0) return '#()';
    if (isPureLiteral(v)) return `#(${v.map(stringifyLiteralElement).join(' ')})`;
    return `(OrderedCollection new ${v.map((el) => `add: ${stringify(el)}`).join('; ')}; yourself)`;
  }
  if (v instanceof Set) {
    if (v.size === 0) return '(Set new)';
    return `(Set new ${Array.from(v).map((el) => `add: ${stringify(el)}`).join('; ')}; yourself)`;
  }
  if (v instanceof Map) {
    if (v.size === 0) return '(Dictionary new)';
    const parts = Array.from(v.entries()).map(([k, val]) => `at: ${stringify(k)} put: ${stringify(val)}`);
    return `(Dictionary new ${parts.join('; ')}; yourself)`;
  }
  if (v instanceof StoreRecord) {
    const entries = Object.entries(v.fields);
    if (entries.length === 0) return `(${v.className} new)`;
    return `(${v.className} ${entries.map(([k, val]) => `${k}: ${stringify(val)}`).join(' ')})`;
  }
  if (typeof v === 'object') {
    const entries = Object.entries(v);
    if (entries.length === 0) return '(Dictionary new)';
    const parts = entries.map(([k, val]) => `at: ${escapeSingleQuoted(k)} put: ${stringify(val)}`);
    return `(Dictionary new ${parts.join('; ')}; yourself)`;
  }
  throw new StoreStringError(`Unsupported value type: ${typeof v}`);
}

export function parseChunks(input, options = {}) {
  const frames = [];
  let i = 0;
  const n = input.length;
  let pendingHeader = null;

  const readChunkBody = () => {
    let out = '';
    while (i < n) {
      if (input[i] === '!') {
        if (input[i + 1] === '!') { out += '!'; i += 2; continue; }
        i++;
        return out;
      }
      out += input[i++];
    }
    throw new StoreStringError('Truncated chunk: missing terminating !', i);
  };

  while (i < n) {
    while (i < n && /\s/.test(input[i])) i++;
    if (i >= n) break;
    if (input[i] === '!') {
      i++;
      // An empty terminator chunk (like "! !" at the end of a Smalltalk fileout section)
      // has only whitespace or EOF following the bang.
      let j = i;
      while (j < n && /\s/.test(input[j])) j++;
      if (j >= n) break;
      const headerBody = readChunkBody().trim();
      if (headerBody.length === 0) continue;
      pendingHeader = parse(headerBody, options);
      continue;
    }
    const body = readChunkBody().trim();
    if (body.length === 0) continue;
    frames.push(new StoreChunk(parse(body, options), pendingHeader));
    pendingHeader = null;
  }

  if (pendingHeader !== null) {
    throw new StoreStringError('Dangling header chunk without payload', i);
  }
  return frames;
}

const escapeChunk = (s) => s.replaceAll('!', '!!');

export function stringifyChunks(chunks) {
  return chunks.map((chunk) => {
    const head = chunk.header ? `!${escapeChunk(stringify(chunk.header))}!\n` : '';
    return `${head}${escapeChunk(stringify(chunk.value))}!\n`;
  }).join('');
}
