import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  parse,
  stringify,
  parseChunks,
  stringifyChunks,
  StoreSymbol,
  StoreChar,
  StoreAssociation,
  StorePoint,
  StoreRecord,
  StoreStringError,
} from '../src/storestring.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const conformanceDir = path.resolve(__dirname, '../../conformance');

function toTagged(v) {
  if (v === null) return { type: 'nil' };
  if (typeof v === 'boolean') return { type: 'bool', value: v };
  if (typeof v === 'number') {
    return Number.isInteger(v) ? { type: 'int', value: v } : { type: 'float', value: v };
  }
  if (typeof v === 'string') return { type: 'string', value: v };
  if (v instanceof StoreChar) return { type: 'char', value: v.char };
  if (v instanceof StoreSymbol) return { type: 'symbol', value: v.name };
  if (v instanceof Uint8Array) return { type: 'bytes', value: Array.from(v) };
  if (v instanceof StoreAssociation) return { type: 'assoc', key: toTagged(v.key), value: toTagged(v.value) };
  if (v instanceof StorePoint) return { type: 'point', x: toTagged(v.x), y: toTagged(v.y) };
  if (Array.isArray(v)) return { type: 'array', value: v.map(toTagged) };
  if (v instanceof Set) return { type: 'set', value: Array.from(v).map(toTagged) };
  if (v instanceof Map) return { type: 'dict', entries: Array.from(v.entries()).map(([k, val]) => [toTagged(k), toTagged(val)]) };
  if (v instanceof StoreRecord) {
    const fields = {};
    for (const [k, val] of Object.entries(v.fields)) fields[k] = toTagged(val);
    return { type: 'record', class: v.className, fields };
  }
  throw new Error(`Unexpected value: ${v}`);
}

const validCases = JSON.parse(fs.readFileSync(path.join(conformanceDir, 'valid.json'), 'utf8'));
for (const tc of validCases) {
  test(`valid: ${tc.name}`, () => {
    const parsed = parse(tc.input);
    const tagged = toTagged(parsed);
    // For float cases like 200.0, JS treats 200.0 as integer 200; normalize float expectation comparison
    const normalize = (node) => {
      if (node && typeof node === 'object') {
        if (node.type === 'float' && Number.isInteger(node.value)) {
          return { type: 'int', value: node.value };
        }
        if (Array.isArray(node)) return node.map(normalize);
        const out = {};
        for (const [k, v] of Object.entries(node)) out[k] = normalize(v);
        return out;
      }
      return node;
    };
    assert.deepEqual(tagged, normalize(tc.expected));

    // Round-trip stringify -> parse
    const encoded = stringify(parsed);
    const reparsed = parse(encoded);
    assert.deepEqual(toTagged(reparsed), tagged);
  });
}

const invalidCases = JSON.parse(fs.readFileSync(path.join(conformanceDir, 'invalid.json'), 'utf8'));
for (const tc of invalidCases) {
  test(`invalid: ${tc.name}`, () => {
    assert.throws(() => parse(tc.input), StoreStringError);
  });
}

const chunkCases = JSON.parse(fs.readFileSync(path.join(conformanceDir, 'chunks.json'), 'utf8'));
for (const tc of chunkCases) {
  test(`chunks: ${tc.name}`, () => {
    const frames = parseChunks(tc.input);
    const actual = frames.map((f) => ({
      header: f.header === null ? null : toTagged(f.header),
      value: toTagged(f.value),
    }));
    assert.deepEqual(actual, tc.expected);

    // Round-trip chunks
    const encoded = stringifyChunks(frames);
    const reparsed = parseChunks(encoded).map((f) => ({
      header: f.header === null ? null : toTagged(f.header),
      value: toTagged(f.value),
    }));
    assert.deepEqual(reparsed, actual);
  });
}

test('chunks: rejects truncated trailing chunk', () => {
  assert.throws(() => parseChunks("#(1 2)! Dictionary new at: #a put: 1"), StoreStringError);
});
