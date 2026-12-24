// The random values of the web's `crypto`, which node:crypto has too.

import { checkBoolean, checkObject } from 'internal/errors';
import { fill_random } from 'native:crypto';

const INTEGERS = new Set([
  'Int8Array',
  'Uint8Array',
  'Uint8ClampedArray',
  'Int16Array',
  'Uint16Array',
  'Int32Array',
  'Uint32Array',
  'BigInt64Array',
  'BigUint64Array',
]);
const kindOf = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Uint8Array.prototype), Symbol.toStringTag).get;

export function getRandomValues(array) {
  if (!INTEGERS.has(kindOf.call(array))) {
    throw new DOMException('The data argument must be an integer-type TypedArray', 'TypeMismatchError');
  }
  if (array.byteLength > 65536) {
    throw new DOMException('The requested length exceeds 65,536 bytes', 'QuotaExceededError');
  }
  fill_random(array);
  return array;
}

const HEX = Array.from({ length: 256 }, (_, byte) => byte.toString(16).padStart(2, '0'));
const UUID = 16;
const cache = new Uint8Array(UUID * 128);
let next = cache.length;

export function randomUUID(options) {
  if (options !== undefined) checkObject(options, 'options');
  const { disableEntropyCache = false } = options || {};
  checkBoolean(disableEntropyCache, 'options.disableEntropyCache');
  if (disableEntropyCache || next === cache.length) {
    fill_random(cache);
    next = 0;
  }
  const bytes = cache.subarray(next, (next += UUID));
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  let text = '';
  for (let index = 0; index < UUID; index++) {
    if (index === 4 || index === 6 || index === 8 || index === 10) text += '-';
    text += HEX[bytes[index]];
  }
  return text;
}
