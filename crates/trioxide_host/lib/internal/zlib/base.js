// What the streams and the functions of node:zlib have in common, whatever they compress with. A
// kind of codec is `{ flushes, flush, finishFlush, fullFlush, create }`: the greatest of its ways
// to flush, those it uses by itself, and what makes one from the program's options.

import { Buffer, kMaxLength } from 'buffer';
import { checkFunction, codedError, invalidArgumentType, outOfRange } from 'internal/errors';
import { Transform, finished } from 'stream';

const CHUNK = 16384;
const LEAST_CHUNK = 64;
const kFlush = Symbol('kFlush');
const kError = Symbol('kError');
const kIsJunkRefused = Symbol('kIsJunkRefused');

/** A number of the options', or what it is if it's left out. */
export function optionalNumber(value, name, least, most, otherwise) {
  if (value === undefined || Number.isNaN(value)) return otherwise;
  if (typeof value !== 'number') throw invalidArgumentType(name, 'of type number', value);
  if (!Number.isFinite(value)) throw outOfRange(name, 'a finite number', value);
  if (value < least || value > most) throw outOfRange(name, `>= ${least} and <= ${most}`, value);
  return value;
}

/** Bytes of any kind as a Buffer that shares them, or `undefined`. */
export function bytesOf(data) {
  if (ArrayBuffer.isView(data)) {
    return data instanceof Uint8Array ? data : Buffer.from(data.buffer, data.byteOffset, data.byteLength);
  }
  if (data instanceof ArrayBuffer || data instanceof SharedArrayBuffer) return Buffer.from(data);
  return undefined;
}

/** A codec of Rust's, which only does one thing at a time. */
export class Handle {
  #codec;
  #isBusy = false;
  #isClosed = false;

  constructor(codec) {
    if (Array.isArray(codec)) throw codedError(Error, 'ERR_ZLIB_INITIALIZATION_FAILED', codec[0]);
    this.#codec = codec;
  }

  /** Takes input, or goes on with what is left of it if there is none. */
  writeSync(input, flush, space) {
    return this.#codec(0, input, flush, space);
  }

  write(input, flush, space, done) {
    this.#isBusy = true;
    this.#codec(0, input, flush, space, (result) => {
      this.#isBusy = false;
      if (this.#isClosed) this.#codec = undefined;
      done(result);
    });
  }

  reset() {
    this.#check(this.#codec(1));
  }

  params(level) {
    this.#check(this.#codec(2, undefined, level));
  }

  #check(problem) {
    if (problem) throw codecError(problem);
  }

  close() {
    this.#isClosed = true;
    if (!this.#isBusy) this.#codec = undefined;
  }
}

const codecError = ([message, errno, code]) => Object.assign(new Error(message), { errno, code });
const isProblem = (result) => result.length === 3;

const tooLarge = (most) =>
  codedError(RangeError, 'ERR_BUFFER_TOO_LARGE', `Cannot create a Buffer larger than ${most} bytes`);

function readOptions(options, kind) {
  let { flush, finishFlush } = kind;
  let chunkSize = CHUNK;
  let maxOutputLength = kMaxLength;
  if (options) {
    chunkSize = optionalNumber(options.chunkSize, 'options.chunkSize', -Infinity, Infinity, CHUNK);
    if (chunkSize < LEAST_CHUNK) throw outOfRange('options.chunkSize', `>= ${LEAST_CHUNK}`, chunkSize);
    flush = optionalNumber(options.flush, 'options.flush', 0, kind.flushes, flush);
    finishFlush = optionalNumber(options.finishFlush, 'options.finishFlush', 0, kind.flushes, finishFlush);
    maxOutputLength = optionalNumber(
      options.maxOutputLength, 'options.maxOutputLength', 1, kMaxLength, kMaxLength,
    );
  }
  return { chunkSize, flush, finishFlush, maxOutputLength };
}

export function ZlibBase(options, kind, handle) {
  const own = readOptions(options, kind);
  const isPlain = !options?.encoding && !options?.objectMode && !options?.writableObjectMode;
  const plain = isPlain ? options : { ...options, encoding: null, objectMode: false, writableObjectMode: false };
  Transform.call(this, { autoDestroy: true, ...plain });
  this[kError] = null;
  this.bytesWritten = 0;
  this._handle = handle;
  this._outOffset = 0;
  this._chunkSize = own.chunkSize;
  this._defaultFlushFlag = own.flush;
  this._finishFlushFlag = own.finishFlush;
  this._defaultFullFlushFlag = kind.fullFlush;
  this._info = options?.info;
  this._maxOutputLength = own.maxOutputLength;
  this[kIsJunkRefused] = options?.rejectGarbageAfterEnd === true;
}
export function inherit(constructor, parent) {
  Object.setPrototypeOf(constructor.prototype, parent.prototype);
  Object.setPrototypeOf(constructor, parent);
}
inherit(ZlibBase, Transform);

// How strong each of zlib's ways to flush is.
const STRENGTH = [0, 2, 3, 4, 5, 1];
const stronger = (first, second) => (STRENGTH[first] > STRENGTH[second] ? first : second);

/** Empty chunks that tell the stream to flush, among those that it's given. */
const flushBuffers = STRENGTH.map((_, flush) => Object.assign(Buffer.alloc(0), { [kFlush]: flush }));

function close(engine) {
  engine._handle?.close();
  engine._handle = null;
}

function processChunkSync(engine, chunk, flush) {
  let problem;
  engine.on('error', (error) => {
    problem = error;
  });
  try {
    const { output, read } = processSync(engine._handle, chunk, flush, engine._chunkSize, engine._maxOutputLength);
    engine.bytesWritten = read;
    if (problem) throw problem;
    return output;
  } finally {
    close(engine);
  }
}

/** Gives a codec everything at once. */
function processSync(handle, chunk, flush, chunkSize, most) {
  const parts = [];
  let length = 0;
  let input = chunk;
  for (;;) {
    const result = handle.writeSync(input, flush, chunkSize);
    if (isProblem(result)) throw codecError(result);
    const [output, left] = result;
    input = undefined;
    if (output.length > 0) parts.push(output);
    length += output.length;
    if (length > most) throw tooLarge(most);
    if (output.length < chunkSize) {
      const all = parts.length === 1 ? parts[0] : Buffer.concat(parts, length);
      return { output: all, read: chunk.byteLength - left };
    }
  }
}

function processChunk(engine, chunk, flush, callback) {
  if (!engine._handle) return process.nextTick(callback);
  const handle = engine._handle;
  let input = chunk;
  let available = chunk.byteLength;
  const write = () => {
    const space = engine._chunkSize - engine._outOffset;
    handle.write(input, flush, space, (result) => finish(result, space));
    input = undefined;
  };
  const finish = (result, space) => {
    if (engine.destroyed) return callback();
    if (isProblem(result)) {
      const error = codecError(result);
      engine.destroy(error);
      engine[kError] = error;
      return undefined;
    }
    const [output, left] = result;
    engine.bytesWritten += available - left;
    available = left;
    let isFull = false;
    if (output.length > 0) {
      engine._outOffset += output.length;
      isFull = !engine.push(output);
    }
    if (engine.destroyed) return callback();
    if (engine._outOffset >= engine._chunkSize) engine._outOffset = 0;
    if (output.length === space) {
      if (!isFull) return write();
      // The rest waits until someone reads.
      const read = engine._read;
      engine._read = (size) => {
        engine._read = read;
        write();
        engine._read(size);
      };
      return undefined;
    }
    if (left > 0) {
      // The data has ended before the input.
      if (engine[kIsJunkRefused]) {
        const error = codedError(
          TypeError,
          'ERR_TRAILING_JUNK_AFTER_STREAM_END',
          'Trailing junk found after the end of the compressed stream',
        );
        engine.destroy(error);
        return callback(error);
      }
      engine.push(null);
    }
    return callback();
  };
  return write();
}

Object.defineProperties(ZlibBase.prototype, {
  _closed: {
    get() {
      return !this._handle;
    },
    configurable: true,
    enumerable: true,
  },
  bytesRead: {
    get() {
      return this.bytesWritten;
    },
    set(value) {
      this.bytesWritten = value;
    },
    configurable: true,
    enumerable: true,
  },
});

Object.assign(ZlibBase.prototype, {
  reset() {
    if (!this._handle) throw codedError(Error, 'ERR_INTERNAL_ASSERTION', 'zlib binding closed');
    return this._handle.reset();
  },

  _flush(callback) {
    this._transform(Buffer.alloc(0), '', callback);
  },

  _final(callback) {
    callback();
  },

  flush(kind, callback) {
    if (typeof kind === 'function' || (kind === undefined && !callback)) {
      callback = kind;
      kind = this._defaultFullFlushFlag;
    }
    if (this.writableFinished) {
      if (callback) process.nextTick(callback);
    } else if (this.writableEnded) {
      if (callback) this.once('end', callback);
    } else {
      this.write(flushBuffers[kind], '', callback);
    }
  },

  close(callback) {
    if (callback) finished(this, callback);
    this.destroy();
  },

  _destroy(error, callback) {
    close(this);
    callback(error);
  },

  _transform(chunk, encoding, callback) {
    let flush = chunk[kFlush] ?? this._defaultFlushFlag;
    if (this.writableEnded && this.writableLength === chunk.byteLength) {
      flush = stronger(flush, this._finishFlushFlag);
    }
    processChunk(this, chunk, flush, callback);
  },

  _processChunk(chunk, flush, callback) {
    if (typeof callback === 'function') return processChunk(this, chunk, flush, callback);
    return processChunkSync(this, chunk, flush);
  },
});

/** The functions that do everything in one step, such as `gzip` and `gzipSync`. */
export function oneStep(Class, kind) {
  function withCallback(buffer, options, callback) {
    if (typeof options === 'function') {
      callback = options;
      options = {};
    }
    const engine = new Class(options);
    checkFunction(callback, 'callback');
    const parts = [];
    let length = 0;
    engine.on('data', (part) => {
      parts.push(part);
      length += part.length;
      if (length > engine._maxOutputLength) {
        engine.close();
        engine.removeAllListeners('end');
        callback(tooLarge(engine._maxOutputLength));
      }
    });
    engine.on('error', (error) => {
      engine.removeAllListeners('end');
      callback(error);
    });
    engine.on('end', () => {
      const all = parts.length === 1 ? parts[0] : Buffer.concat(parts, length);
      engine.close();
      callback(null, engine._info ? { buffer: all, engine } : all);
    });
    engine.end(bytesOf(buffer) ?? buffer);
  }

  function sync(buffer, options) {
    // Without someone to see the stream, there's no need for one.
    const engine = options?.info ? new Class(options) : undefined;
    const handle = engine?._handle ?? kind.create(options).handle;
    const { chunkSize, finishFlush, maxOutputLength } = readOptions(options, kind);
    const bytes = typeof buffer === 'string' ? Buffer.from(buffer) : bytesOf(buffer);
    if (!bytes) {
      throw invalidArgumentType(
        'buffer', 'of type string or an instance of Buffer, TypedArray, DataView, or ArrayBuffer', buffer,
      );
    }
    if (engine) return { buffer: processChunkSync(engine, bytes, finishFlush), engine };
    return processSync(handle, bytes, finishFlush, chunkSize, maxOutputLength).output;
  }

  return [withCallback, sync];
}

/** Reads `options.params`, whose keys are numbers up to `most`, as pairs. */
export function readParameters(options, most, code, library) {
  const pairs = [];
  for (const [key, value] of Object.entries(options?.params ?? {})) {
    const number = +key;
    if (Number.isNaN(number) || number < 0 || number > most) {
      throw codedError(RangeError, code, `${key} is not a valid ${library} parameter`);
    }
    if (typeof value !== 'number' && typeof value !== 'boolean') {
      throw invalidArgumentType('options.params[key]', 'of type number', value);
    }
    pairs.push(number, +value);
  }
  return pairs;
}
