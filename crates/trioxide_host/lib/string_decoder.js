// node:string_decoder

import { Buffer } from 'buffer';
import { codedError, invalidArgumentType } from 'internal/errors';
import { encoding as encodingOf } from 'native:buffer';

/** How many bytes a character has whose first byte this is, or none if no character starts so. */
function lengthOf(byte) {
  if ((byte & 0xe0) === 0xc0) return 2;
  if ((byte & 0xf0) === 0xe0) return 3;
  return (byte & 0xf8) === 0xf0 ? 4 : 0;
}

/** What is left for later at the end of `bytes`: how many bytes, and how many they lack. */
const CUTS = {
  __proto__: null,
  utf8(bytes) {
    const last = bytes.length - 1;
    if (bytes[last] < 0x80) return [0, 0];
    for (let count = 1; count <= 4 && count <= bytes.length; count++) {
      const byte = bytes[last + 1 - count];
      if ((byte & 0xc0) === 0x80) continue;
      const length = lengthOf(byte);
      return count < length ? [count, length - count] : [0, 0];
    }
    return [0, 0];
  },
  utf16le(bytes) {
    if (bytes.length % 2 === 1) return [1, 1];
    return (bytes[bytes.length - 1] & 0xfc) === 0xd8 ? [2, 2] : [0, 0];
  },
  base64(bytes) {
    const count = bytes.length % 3;
    return count === 0 ? [0, 0] : [count, 3 - count];
  },
};
CUTS.base64url = CUTS.base64;

export class StringDecoder {
  #cut;
  /** The start of a character, and how many bytes it lacks. */
  #kept = Buffer.alloc(4);
  #count = 0;
  #lacks = 0;

  constructor(encoding = 'utf8') {
    this.encoding = encodingOf(encoding);
    if (this.encoding === undefined) {
      throw codedError(TypeError, 'ERR_UNKNOWN_ENCODING', `Unknown encoding: ${encoding}`);
    }
    this.#cut = CUTS[this.encoding];
  }

  write(chunk) {
    if (typeof chunk === 'string') return chunk;
    if (!ArrayBuffer.isView(chunk)) {
      throw invalidArgumentType('buf', 'an instance of Buffer, TypedArray, or DataView', chunk);
    }
    let bytes = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
    if (this.#cut === undefined || bytes.length === 0) return bytes.toString(this.encoding);
    let text = '';
    if (this.#lacks > 0) {
      const taken = this.#take(bytes);
      bytes = bytes.subarray(taken);
      if (this.#lacks === 0) {
        text = this.#kept.toString(this.encoding, 0, this.#count);
        this.#count = 0;
      }
      if (bytes.length === 0) return text;
    }
    [this.#count, this.#lacks] = this.#cut(bytes);
    if (this.#count === 0) return text + bytes.toString(this.encoding);
    const end = bytes.length - this.#count;
    bytes.copy(this.#kept, 0, end);
    return text + bytes.toString(this.encoding, 0, end);
  }

  /** Adds to the character that was cut, and returns how many bytes were of it. */
  #take(bytes) {
    let count = Math.min(bytes.length, this.#lacks);
    if (this.encoding === 'utf8') {
      // Another character may begin before this one is complete.
      const other = bytes.subarray(0, count).findIndex((byte) => (byte & 0xc0) !== 0x80);
      if (other !== -1) {
        count = other;
        this.#lacks = count;
      }
    }
    bytes.copy(this.#kept, this.#count, 0, count);
    this.#count += count;
    this.#lacks -= count;
    return count;
  }

  end(chunk) {
    const text = chunk === undefined ? '' : this.write(chunk);
    // Half of a UTF-16 code unit is nothing.
    if (this.encoding === 'utf16le' && this.#count % 2 === 1) {
      this.#count--;
      this.#lacks--;
    }
    if (this.#count === 0) return text;
    const rest = this.#kept.toString(this.encoding, 0, this.#count);
    [this.#count, this.#lacks] = [0, 0];
    return text + rest;
  }

  text(bytes, offset) {
    [this.#count, this.#lacks] = [0, 0];
    return this.write(bytes.slice(offset));
  }

  get lastChar() {
    return this.#kept.subarray(0);
  }

  get lastNeed() {
    return this.#lacks;
  }

  get lastTotal() {
    return this.#count + this.#lacks;
  }
}

export default { StringDecoder };
