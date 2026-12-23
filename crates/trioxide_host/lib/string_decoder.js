// node:string_decoder

import { Buffer } from 'buffer';
import { codedError } from 'internal/errors';
import { encoding as encodingOf } from 'native:buffer';

/** How many bytes at the end of `bytes` base64 leaves for later. */
const extra = (bytes) => bytes.length % 3;

export class StringDecoder {
  #decoder;
  #rest = Buffer.alloc(0);

  constructor(encoding = 'utf8') {
    this.encoding = encodingOf(encoding);
    if (this.encoding === undefined) {
      throw codedError(TypeError, 'ERR_UNKNOWN_ENCODING', `Unknown encoding: ${encoding}`);
    }
    if (this.encoding === 'utf8') this.#decoder = new TextDecoder('utf-8', { ignoreBOM: true });
    if (this.encoding === 'utf16le') this.#decoder = new TextDecoder('utf-16le', { ignoreBOM: true });
  }

  write(chunk) {
    if (typeof chunk === 'string') return chunk;
    if (this.#decoder) return this.#decoder.decode(chunk, { stream: true });
    if (!this.encoding.startsWith('base64')) return chunk.toString(this.encoding);
    const bytes = this.#rest.length > 0 ? Buffer.concat([this.#rest, chunk]) : chunk;
    const end = bytes.length - extra(bytes);
    this.#rest = bytes.subarray(end);
    return bytes.toString(this.encoding, 0, end);
  }

  end(chunk) {
    const text = chunk === undefined ? '' : this.write(chunk);
    if (this.#decoder) return text + this.#decoder.decode();
    const rest = this.#rest.toString(this.encoding);
    this.#rest = Buffer.alloc(0);
    return text + rest;
  }
}

export default { StringDecoder };
