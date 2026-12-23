// `CompressionStream` and `DecompressionStream` of the Compression Standard, with Node's errors.

import { codedError, invalidArgumentType } from 'internal/errors';
import { custom, defineInterface, showAs } from 'internal/streams/common';
import { TransformStream } from 'internal/streams/transform';
import { compressor, decompressor } from 'native:zlib';

function checkFormat(name, format) {
  if (format === 'gzip' || format === 'deflate' || format === 'deflate-raw') return format;
  throw codedError(TypeError, 'ERR_INVALID_ARG_VALUE', `Failed to construct '${name}': 1st argument `
    + `value '${format}' is not a valid enum value of type CompressionFormat.`);
}

function bytesOf(chunk) {
  // Node takes text too, but no `ArrayBuffer`, which the standard asks for.
  if (typeof chunk === 'string') return new TextEncoder().encode(chunk);
  if (chunk === null) {
    throw codedError(TypeError, 'ERR_STREAM_NULL_VALUES', 'May not write null values to stream');
  }
  if (chunk instanceof ArrayBuffer) return new Uint8Array(chunk);
  if (ArrayBuffer.isView(chunk)) {
    return new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength);
  }
  throw invalidArgumentType(
    'chunk', 'of type string or an instance of Buffer, TypedArray, or DataView', chunk,
  );
}

function zlibError(message) {
  const isCut = message === 'unexpected end of file';
  const code = isCut ? 'Z_BUF_ERROR' : 'Z_DATA_ERROR';
  const cause = Object.assign(new Error(message), { errno: isCut ? -5 : -3, code });
  return Object.assign(new TypeError(undefined, { cause }), { code });
}

function enqueue(controller, bytes) {
  if (bytes.length > 0) controller.enqueue(bytes);
}

export class CompressionStream {
  #transform;

  constructor(format) {
    const compress = compressor(checkFormat('CompressionStream', `${format}`));
    this.#transform = new TransformStream({
      transform: (chunk, controller) => enqueue(controller, compress(bytesOf(chunk))),
      flush: (controller) => enqueue(controller, compress()),
    });
  }

  get readable() {
    return this.#transform.readable;
  }

  get writable() {
    return this.#transform.writable;
  }

  [custom](depth, options, inspect) {
    const { readable, writable } = this;
    return showAs('CompressionStream', { readable, writable }, depth, options, inspect);
  }
}
defineInterface(CompressionStream, ['readable', 'writable']);

export class DecompressionStream {
  #transform;

  constructor(format) {
    const decompress = decompressor(checkFormat('DecompressionStream', `${format}`));
    this.#transform = new TransformStream({
      transform: (chunk, controller) => {
        const result = decompress(bytesOf(chunk));
        if (typeof result === 'string') throw zlibError(result);
        const [bytes, hasMore] = result;
        enqueue(controller, bytes);
        if (hasMore) {
          throw codedError(TypeError, 'ERR_TRAILING_JUNK_AFTER_STREAM_END',
            'Trailing junk found after the end of the compressed stream');
        }
      },
      flush: () => {
        const problem = decompress();
        if (problem !== undefined) throw zlibError(problem);
      },
    });
  }

  get readable() {
    return this.#transform.readable;
  }

  get writable() {
    return this.#transform.writable;
  }

  [custom](depth, options, inspect) {
    const { readable, writable } = this;
    return showAs('DecompressionStream', { readable, writable }, depth, options, inspect);
  }
}
defineInterface(DecompressionStream, ['readable', 'writable']);
