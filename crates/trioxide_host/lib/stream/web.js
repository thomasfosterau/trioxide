// The streams of the web platform, which are also globals.

import { codedError, invalidArgumentType } from 'internal/errors';
import { ReadableByteStreamController, ReadableStreamBYOBRequest } from 'internal/streams/bytes';
import { custom, defineGlobals, defineInterface, showAs } from 'internal/streams/common';
import { CompressionStream, DecompressionStream } from 'internal/streams/compression';
import {
  ReadableStream, ReadableStreamBYOBReader, ReadableStreamDefaultController,
  ReadableStreamDefaultReader,
} from 'internal/streams/readable';
import { TransformStream, TransformStreamDefaultController } from 'internal/streams/transform';
import {
  WritableStream, WritableStreamDefaultController, WritableStreamDefaultWriter,
} from 'internal/streams/writable';

function highWaterMarkOf(init) {
  if (init === null || typeof init !== 'object') throw invalidArgumentType('init', 'of type object', init);
  if (init.highWaterMark === undefined) {
    throw codedError(TypeError, 'ERR_MISSING_OPTION', 'init.highWaterMark is required');
  }
  return +init.highWaterMark;
}

// Every strategy of a kind has the same function.
const byteSize = { size: (chunk) => chunk.byteLength }.size;
const countSize = { size: () => 1 }.size;

class ByteLengthQueuingStrategy {
  #highWaterMark;

  constructor(init) {
    this.#highWaterMark = highWaterMarkOf(init);
  }

  get highWaterMark() {
    return this.#highWaterMark;
  }

  get size() {
    this.#highWaterMark;
    return byteSize;
  }

  [custom](depth, options, inspect) {
    const { highWaterMark } = this;
    return showAs('ByteLengthQueuingStrategy', { highWaterMark }, depth, options, inspect);
  }
}
defineInterface(ByteLengthQueuingStrategy, ['highWaterMark', 'size']);

class CountQueuingStrategy {
  #highWaterMark;

  constructor(init) {
    this.#highWaterMark = highWaterMarkOf(init);
  }

  get highWaterMark() {
    return this.#highWaterMark;
  }

  get size() {
    this.#highWaterMark;
    return countSize;
  }

  [custom](depth, options, inspect) {
    const { highWaterMark } = this;
    return showAs('CountQueuingStrategy', { highWaterMark }, depth, options, inspect);
  }
}
defineInterface(CountQueuingStrategy, ['highWaterMark', 'size']);

class TextEncoderStream {
  #encoder = new TextEncoder();
  #transform;
  /** The first half of a surrogate pair, whose second half may come in the next chunk. */
  #pending = '';

  constructor() {
    this.#transform = new TransformStream({
      transform: (chunk, controller) => {
        let text = this.#pending + String(chunk);
        const last = text.charCodeAt(text.length - 1);
        const isHalf = last >= 0xd800 && last <= 0xdbff;
        this.#pending = isHalf ? text.at(-1) : '';
        if (isHalf) text = text.slice(0, -1);
        if (text !== '') controller.enqueue(this.#encoder.encode(text));
      },
      flush: (controller) => {
        if (this.#pending !== '') controller.enqueue(new Uint8Array([0xef, 0xbf, 0xbd]));
      },
    });
  }

  get encoding() {
    return this.#encoder.encoding;
  }

  get readable() {
    return this.#transform.readable;
  }

  get writable() {
    return this.#transform.writable;
  }

  [custom](depth, options, inspect) {
    const { encoding, readable, writable } = this;
    return showAs('TextEncoderStream', { encoding, readable, writable }, depth, options, inspect);
  }
}

class TextDecoderStream {
  #decoder;
  #transform;

  constructor(encoding = 'utf-8', options = {}) {
    this.#decoder = new TextDecoder(encoding, options);
    this.#transform = new TransformStream({
      transform: (chunk, controller) => {
        if (chunk === undefined) throw invalidArgumentType('chunk', 'of type string', chunk);
        const text = this.#decoder.decode(chunk, { stream: true });
        if (text !== '') controller.enqueue(text);
      },
      flush: (controller) => {
        const text = this.#decoder.decode();
        if (text !== '') controller.enqueue(text);
        controller.terminate();
      },
    });
  }

  get encoding() {
    return this.#decoder.encoding;
  }

  get fatal() {
    return this.#decoder.fatal;
  }

  get ignoreBOM() {
    return this.#decoder.ignoreBOM;
  }

  get readable() {
    return this.#transform.readable;
  }

  get writable() {
    return this.#transform.writable;
  }

  [custom](depth, options, inspect) {
    const { encoding, fatal, ignoreBOM, readable, writable } = this;
    const properties = { encoding, fatal, ignoreBOM, readable, writable };
    return showAs('TextDecoderStream', properties, depth, options, inspect);
  }
}
// Node gives these two no `Symbol.toStringTag`.
for (const Class of [TextEncoderStream, TextDecoderStream]) {
  defineInterface(Class, Object.getOwnPropertyNames(Class.prototype).filter((name) => name !== 'constructor'));
  delete Class.prototype[Symbol.toStringTag];
}

const classes = {
  ReadableStream,
  ReadableStreamDefaultReader,
  ReadableStreamBYOBReader,
  ReadableStreamBYOBRequest,
  ReadableByteStreamController,
  ReadableStreamDefaultController,
  TransformStream,
  TransformStreamDefaultController,
  WritableStream,
  WritableStreamDefaultController,
  WritableStreamDefaultWriter,
  ByteLengthQueuingStrategy,
  CountQueuingStrategy,
  TextEncoderStream,
  TextDecoderStream,
  CompressionStream,
  DecompressionStream,
};
defineGlobals(classes);

export {
  ByteLengthQueuingStrategy, CompressionStream, CountQueuingStrategy, DecompressionStream,
  ReadableByteStreamController, ReadableStream,
  ReadableStreamBYOBReader, ReadableStreamBYOBRequest, ReadableStreamDefaultController,
  ReadableStreamDefaultReader, TextDecoderStream, TextEncoderStream, TransformStream,
  TransformStreamDefaultController, WritableStream, WritableStreamDefaultController,
  WritableStreamDefaultWriter,
};
export default classes;
