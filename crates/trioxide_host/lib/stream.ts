// node:stream

import { EventEmitter } from 'events';
import { Buffer } from 'buffer';
import { AbortError, checkFunction, checkInteger, codedError, invalidArgumentType, invalidArgumentValue, outOfRange } from 'internal/errors';
import { provided, required } from 'internal/optional';
import { StringDecoder } from 'string_decoder';

const nop = () => {};

const prematureClose = () =>
  codedError(Error, 'ERR_STREAM_PREMATURE_CLOSE', 'Premature close');
const destroyedError = (name) =>
  codedError(Error, 'ERR_STREAM_DESTROYED', `Cannot call ${name} after a stream was destroyed`);

function notImplemented(method) {
  return codedError(Error, 'ERR_METHOD_NOT_IMPLEMENTED', `The ${method} method is not implemented`);
}

function defineAll(target, members) {
  for (const key of Reflect.ownKeys(members)) {
    const descriptor = Object.getOwnPropertyDescriptor(members, key);
    descriptor.enumerable = descriptor.get === undefined && typeof key === 'string';
    Object.defineProperty(target, key, descriptor);
  }
}

function inherit(constructor, parent) {
  Object.setPrototypeOf(constructor.prototype, parent.prototype);
  Object.setPrototypeOf(constructor, parent);
}

let defaultHighWaterMark = 64 * 1024;
let defaultObjectHighWaterMark = 16;

export function getDefaultHighWaterMark(objectMode) {
  return objectMode ? defaultObjectHighWaterMark : defaultHighWaterMark;
}

export function setDefaultHighWaterMark(objectMode, value) {
  checkInteger(value, 'value', 0);
  if (objectMode) defaultObjectHighWaterMark = value;
  else defaultHighWaterMark = value;
}

function highWaterMark(options, own, isDuplex, objectMode) {
  const value = options.highWaterMark ?? (isDuplex ? options[own] : undefined);
  if (value == null) return getDefaultHighWaterMark(objectMode);
  if (!Number.isInteger(value) || value < 0) {
    const name = isDuplex ? `options.${own}` : 'options.highWaterMark';
    throw codedError(
      TypeError,
      'ERR_INVALID_ARG_VALUE',
      `The property '${name}' is invalid. Received ${value}`,
    );
  }
  return Math.floor(value);
}

// The parent of all streams.

export function Stream(options) {
  EventEmitter.call(this, options);
}
inherit(Stream, EventEmitter);

/** `pipe` of streams that have neither `read` nor states. */
Stream.prototype.pipe = function pipe(target, options) {
  const source = this;
  const onData = (chunk) => {
    if (target.writable && target.write(chunk) === false) source.pause?.();
  };
  const onDrain = () => {
    if (source.readable) source.resume?.();
  };
  let isEnded = false;
  const onEnd = () => {
    if (!isEnded) target.end();
    isEnded = true;
  };
  const onError = function (error) {
    cleanup();
    if (this.listenerCount('error') === 0) this.emit('error', error);
  };
  const listeners = [
    [source, 'data', onData],
    [target, 'drain', onDrain],
    [source, 'error', onError],
    [target, 'error', onError],
  ];
  if (options?.end !== false) listeners.push([source, 'end', onEnd], [source, 'close', onEnd]);
  const cleanup = () => {
    for (const [emitter, event, listener] of listeners) emitter.removeListener(event, listener);
    for (const [emitter, event] of [[source, 'end'], [source, 'close'], [target, 'close']]) {
      emitter.removeListener(event, cleanup);
    }
  };
  for (const [emitter, event, listener] of listeners) emitter.on(event, listener);
  source.on('end', cleanup);
  source.on('close', cleanup);
  target.on('close', cleanup);
  target.emit('pipe', source);
  return target;
};

// Destroying, which every stream does the same way.

function emitClose(stream) {
  const r: ReadableState = stream._readableState;
  const w: WritableState = stream._writableState;
  if (r) r.closeEmitted = true;
  if (w) w.closeEmitted = true;
  if (r?.emitClose || w?.emitClose) stream.emit('close');
}

/** `stream` can be of another library, as in `fail`. */
function emitError(stream, error) {
  const { _readableState: r, _writableState: w } = stream;
  if (r?.errorEmitted || w?.errorEmitted) return;
  if (r) r.errorEmitted = true;
  if (w) w.errorEmitted = true;
  stream.emit('error', error);
}

function emitErrorAndClose(stream, error) {
  emitError(stream, error);
  emitClose(stream);
}

function destroy(error, callback) {
  const r: ReadableState = this._readableState;
  const w: WritableState = this._writableState;
  if (r?.destroyed || w?.destroyed) {
    callback?.();
    return this;
  }
  if (error) {
    if (w && !w.errored) w.errored = error;
    if (r && !r.errored) r.errored = error;
  }
  if (w) w.destroyed = true;
  if (r) r.destroyed = true;
  if (w ? w.constructed : r.constructed) destroyNow(this, error, callback);
  else {
    this.once('constructed', (reason) => destroyNow(this, reason ?? error, callback));
  }
  return this;
}

function destroyNow(stream, error, callback) {
  const r: ReadableState = stream._readableState;
  const w: WritableState = stream._writableState;
  let isCalled = false;
  const onDestroy = (failure) => {
    if (isCalled) return;
    isCalled = true;
    if (failure) {
      if (w && !w.errored) w.errored = failure;
      if (r && !r.errored) r.errored = failure;
    }
    if (w) w.closed = true;
    if (r) r.closed = true;
    callback?.(failure);
    if (failure) process.nextTick(emitErrorAndClose, stream, failure);
    else process.nextTick(emitClose, stream);
  };
  try {
    stream._destroy(error || null, onDestroy);
  } catch (failure) {
    onDestroy(failure);
  }
}

/** What happens when a stream has an error. It may be of another library, if one is piped there. */
function fail(stream, error, isSync) {
  const { _readableState: r, _writableState: w } = stream;
  if (r?.destroyed || w?.destroyed) return;
  if (r?.autoDestroy || w?.autoDestroy) {
    stream.destroy(error);
    return;
  }
  if (w && !w.errored) w.errored = error;
  if (r && !r.errored) r.errored = error;
  if (isSync) process.nextTick(emitError, stream, error);
  else emitError(stream, error);
}

/** Runs `_construct`, if the stream has one, before anything else. */
function construct(stream, callback) {
  if (typeof stream._construct !== 'function') return;
  const r: ReadableState = stream._readableState;
  const w: WritableState = stream._writableState;
  const isFirst = stream.listenerCount('constructed') === 0;
  if (r) r.constructed = false;
  if (w) w.constructed = false;
  stream.once('constructed', callback);
  if (!isFirst) return;
  let isCalled = false;
  const onConstruct = (error) => {
    if (isCalled) {
      fail(stream, error ?? codedError(Error, 'ERR_MULTIPLE_CALLBACK', 'Callback called multiple times'));
      return;
    }
    isCalled = true;
    if (r) r.constructed = true;
    if (w) w.constructed = true;
    if (w ? w.destroyed : r.destroyed) stream.emit('constructed', error);
    else if (error) fail(stream, error, true);
    else stream.emit('constructed');
  };
  process.nextTick(() => {
    try {
      stream._construct((error) => process.nextTick(onConstruct, error));
    } catch (error) {
      process.nextTick(onConstruct, error);
    }
  });
}

// Readable

class ReadableState {
  constructor(options, isDuplex) {
    this.objectMode = Boolean(options?.objectMode || (isDuplex && options?.readableObjectMode));
    this.highWaterMark = Number(
      options ? highWaterMark(options, 'readableHighWaterMark', isDuplex, this.objectMode) : defaultHighWaterMark,
    );
    this.buffer = [];
    this.length = 0;
    this.pipes = [];
    this.flowing = null;
    this.ended = false;
    this.endEmitted = false;
    /** Whether the next tick may emit `end`. */
    this.isEnding = false;
    this.reading = false;
    this.constructed = true;
    this.sync = true;
    this.needReadable = false;
    this.emittedReadable = false;
    this.readableListening = false;
    this.resumeScheduled = false;
    this.readingMore = false;
    this.dataEmitted = false;
    this.errored = null;
    this.errorEmitted = false;
    this.destroyed = false;
    this.closed = false;
    this.closeEmitted = false;
    this.emitClose = options?.emitClose !== false;
    this.autoDestroy = options?.autoDestroy !== false;
    this.awaitDrainWriters = new Set();
    this.isPaused = false;
    this.decoder = null;
    this.encoding = null;
    this.readable = true;
    if (options?.encoding) {
      this.decoder = new StringDecoder(options.encoding);
      this.encoding = options.encoding;
    }
  }
}

export function Readable(options) {
  if (!(this instanceof Readable)) return new Readable(options);
  const isDuplex = this instanceof Duplex;
  this._readableState = new ReadableState(options, isDuplex);
  if (options) {
    if (typeof options.read === 'function') this._read = options.read;
    if (typeof options.destroy === 'function') this._destroy = options.destroy;
    if (typeof options.construct === 'function') this._construct = options.construct;
    if (options.signal && !isDuplex) addAbortSignal(options.signal, this);
  }
  Stream.call(this, options);
  construct(this, () => {
    if (this._readableState.needReadable) readMore(this, this._readableState);
  });
}
inherit(Readable, Stream);

/** Adds a chunk to the start or the end of a stream's buffer. */
function add(stream, data, encoding, isFirst) {
  const state: ReadableState = stream._readableState;
  let chunk = data;
  if (!state.objectMode) {
    if (typeof chunk === 'string') {
      const own = encoding || 'utf8';
      if (state.encoding !== own) {
        if (isFirst && state.encoding) chunk = Buffer.from(chunk, own).toString(state.encoding);
        else chunk = Buffer.from(chunk, own);
      }
    } else if (chunk instanceof Uint8Array) {
      if (!(chunk instanceof Buffer)) {
        chunk = Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
      }
    } else if (chunk != null) {
      const expected = 'of type string or an instance of Buffer, TypedArray, or DataView';
      fail(stream, invalidArgumentType('chunk', expected, chunk));
      return false;
    }
  }
  if (chunk === null) {
    state.reading = false;
    onEnd(stream, state);
    return false;
  }
  if (!state.objectMode && (chunk === undefined || chunk.length === 0)) {
    if (!isFirst) {
      state.reading = false;
      maybeReadMore(stream, state);
    }
  } else if (isFirst) {
    if (state.endEmitted) {
      fail(stream, codedError(Error, 'ERR_STREAM_UNSHIFT_AFTER_END_EVENT', 'stream.unshift() after end event'));
    } else if (state.destroyed || state.errored) return false;
    else addChunk(stream, state, chunk, true);
  } else if (state.ended) {
    fail(stream, codedError(Error, 'ERR_STREAM_PUSH_AFTER_EOF', 'stream.push() after EOF'));
  } else if (state.destroyed || state.errored) return false;
  else {
    state.reading = false;
    if (state.decoder && typeof chunk !== 'string') {
      chunk = state.decoder.write(chunk);
      if (chunk.length === 0) maybeReadMore(stream, state);
      else addChunk(stream, state, chunk, false);
    } else addChunk(stream, state, chunk, false);
  }
  return !state.ended && (state.length < state.highWaterMark || state.length === 0);
}

function addChunk(stream, state: ReadableState, chunk, isFirst) {
  if (state.flowing && state.length === 0 && !state.sync && stream.listenerCount('data') > 0) {
    state.awaitDrainWriters.clear();
    state.dataEmitted = true;
    stream.emit('data', chunk);
  } else {
    const length = state.objectMode ? 1 : Number(chunk.length);
    state.length += length;
    if (isFirst) state.buffer.unshift(chunk);
    else state.buffer.push(chunk);
    if (state.needReadable) emitReadable(stream, state);
  }
  maybeReadMore(stream, state);
}

function onEnd(stream, state: ReadableState) {
  if (state.ended) return;
  const rest = state.decoder?.end();
  if (rest) {
    state.buffer.push(rest);
    const length = state.objectMode ? 1 : Number(rest.length);
    state.length += length;
  }
  state.ended = true;
  if (state.sync) emitReadable(stream, state);
  else {
    state.needReadable = false;
    state.emittedReadable = true;
    emitReadableNow(stream, state);
  }
}

function emitReadable(stream, state: ReadableState) {
  state.needReadable = false;
  if (state.emittedReadable) return;
  state.emittedReadable = true;
  process.nextTick(emitReadableNow, stream, state);
}

function emitReadableNow(stream, state: ReadableState) {
  if (!state.destroyed && !state.errored && (state.length || state.ended)) {
    stream.emit('readable');
    state.emittedReadable = false;
  }
  state.needReadable = !state.flowing && !state.ended && state.length <= state.highWaterMark;
  flow(stream, state);
}

function maybeReadMore(stream, state: ReadableState) {
  if (state.readingMore || !state.constructed) return;
  state.readingMore = true;
  process.nextTick(readMore, stream, state);
}

function readMore(stream, state: ReadableState) {
  while (
    !state.reading &&
    !state.ended &&
    (state.length < state.highWaterMark || (state.flowing && state.length === 0))
  ) {
    const { length } = state;
    stream.read(0);
    if (length === state.length) break;
  }
  state.readingMore = false;
}

/** How much `read(n)` returns. */
function amount(n: number, state: ReadableState) {
  if (n <= 0 || (state.length === 0 && state.ended)) return 0;
  if (state.objectMode) return 1;
  if (Number.isNaN(n)) {
    return state.flowing && state.length ? state.buffer[0].length : state.length;
  }
  if (n <= state.length) return n;
  return state.ended ? state.length : 0;
}

/** Takes `n` bytes from the buffer. */
function take(n: number, state: ReadableState) {
  const { buffer } = state;
  if (state.length === 0) return null;
  if (state.objectMode) return buffer.shift();
  if (!n || n >= state.length) {
    let all;
    if (state.decoder) all = buffer.join('');
    else if (buffer.length === 1) all = buffer[0];
    else all = Buffer.concat(buffer);
    state.buffer = [];
    return all;
  }
  const parts = [];
  let rest = n;
  while (rest > 0) {
    const first = buffer[0];
    if (first.length <= rest) {
      parts.push(buffer.shift());
      rest -= first.length;
    } else {
      parts.push(first.slice(0, rest));
      buffer[0] = first.slice(rest);
      rest = 0;
    }
  }
  if (parts.length === 1) return parts[0];
  return state.decoder ? parts.join('') : Buffer.concat(parts);
}

function endReadable(stream, state: ReadableState) {
  if (state.endEmitted) return;
  state.ended = true;
  if (state.isEnding) return;
  state.isEnding = true;
  process.nextTick(() => {
    state.isEnding = false;
    if (state.errored || state.closeEmitted || state.endEmitted || state.length > 0) return;
    state.endEmitted = true;
    stream.emit('end');
    const writable: WritableState = stream._writableState;
    if (stream.writable && stream.allowHalfOpen === false) {
      process.nextTick(() => {
        if (stream.writable && !stream.writableEnded && !stream.destroyed) stream.end();
      });
    } else if (state.autoDestroy) {
      const isDone =
        !writable || (writable.autoDestroy && (writable.finished || writable.writable === false));
      if (isDone) stream.destroy();
    }
  });
}

function flow(stream, state: ReadableState) {
  while (state.flowing && stream.read() !== null);
}

function updateListening(stream) {
  const state: ReadableState = stream._readableState;
  state.readableListening = stream.listenerCount('readable') > 0;
  if (state.resumeScheduled && !state.isPaused) state.flowing = true;
  else if (stream.listenerCount('data') > 0) stream.resume();
  else if (!state.readableListening) state.flowing = null;
}

function resumeNow(stream, state: ReadableState) {
  if (!state.reading) stream.read(0);
  state.resumeScheduled = false;
  stream.emit('resume');
  flow(stream, state);
  if (state.flowing && !state.reading) stream.read(0);
}

defineAll(Readable.prototype, {
  destroy,
  _undestroy() {
    this._readableState = new ReadableState({}, false);
  },
  _destroy(error, callback) {
    callback(error);
  },
  [EventEmitter.captureRejectionSymbol](error) {
    this.destroy(error);
  },
  _read() {
    throw notImplemented('_read()');
  },
  push(chunk, encoding) {
    return add(this, chunk, encoding, false);
  },
  unshift(chunk, encoding) {
    return add(this, chunk, encoding, true);
  },
  isPaused() {
    const state: ReadableState = this._readableState;
    return state.isPaused === true || state.flowing === false;
  },
  setEncoding(encoding) {
    const state: ReadableState = this._readableState;
    state.decoder = new StringDecoder(encoding);
    state.encoding = state.decoder.encoding;
    const text = state.buffer.map((chunk) => state.decoder.write(chunk)).join('');
    state.buffer = text === '' ? [] : [text];
    state.length = Number(text.length);
    return this;
  },
  read(size) {
    const state: ReadableState = this._readableState;
    let n: number = size === undefined ? NaN : Math.trunc(size);
    if (n > state.highWaterMark && !state.objectMode) {
      let mark = 1;
      while (mark < n) mark *= 2;
      state.highWaterMark = mark;
    }
    if (n !== 0) state.emittedReadable = false;
    const isFull =
      state.highWaterMark === 0 ? state.length > 0 : state.length >= state.highWaterMark;
    if (n === 0 && state.needReadable && (isFull || state.ended)) {
      if (state.length === 0 && state.ended) endReadable(this, state);
      else emitReadable(this, state);
      return null;
    }
    const asked = n;
    n = amount(n, state);
    if (n === 0 && state.ended) {
      if (state.length === 0) endReadable(this, state);
      return null;
    }
    const isWanted =
      state.needReadable || state.length === 0 || state.length - n < state.highWaterMark;
    if (
      isWanted &&
      !state.ended &&
      !state.reading &&
      !state.destroyed &&
      !state.errored &&
      state.constructed
    ) {
      state.reading = true;
      state.sync = true;
      if (state.length === 0) state.needReadable = true;
      try {
        this._read(state.highWaterMark);
      } catch (error) {
        fail(this, error);
      }
      state.sync = false;
      if (!state.reading) n = amount(asked, state);
    } else if (isWanted && !state.constructed) state.needReadable = true;
    const chunk = n > 0 ? take(n, state) : null;
    if (chunk === null) {
      state.needReadable = state.length <= state.highWaterMark;
      n = 0;
    } else {
      state.length -= n;
      state.awaitDrainWriters.clear();
    }
    if (state.length === 0) {
      if (!state.ended) state.needReadable = true;
      if (asked !== n && state.ended) endReadable(this, state);
    }
    if (chunk !== null && !state.errored && !state.closeEmitted) {
      state.dataEmitted = true;
      this.emit('data', chunk);
    }
    return chunk;
  },
  pipe(target, options) {
    const source = this;
    const state: ReadableState = this._readableState;
    state.pipes.push(target);
    const doesEnd =
      options?.end !== false && target !== process.stdout && target !== process.stderr;
    const onSourceEnd = () => target.end();
    const unpipe = () => source.unpipe(target);
    const last = doesEnd ? onSourceEnd : unpipe;
    if (state.endEmitted) process.nextTick(last);
    else source.once('end', last);
    let onDrain;
    const waitForDrain = () => {
      state.awaitDrainWriters.add(target);
      source.pause();
      if (onDrain) return;
      onDrain = () => {
        state.awaitDrainWriters.delete(target);
        if (state.awaitDrainWriters.size === 0 && source.listenerCount('data') > 0) source.resume();
      };
      target.on('drain', onDrain);
    };
    const onData = (chunk) => {
      if (target.write(chunk) === false && state.pipes.includes(target)) waitForDrain();
    };
    source.on('data', onData);
    const onError = (error) => {
      unpipe();
      target.removeListener('error', onError);
      if (target.listenerCount('error') > 0) return;
      const own = target._writableState || target._readableState;
      if (own && !own.errorEmitted) fail(target, error);
      else target.emit('error', error);
    };
    target.prependListener('error', onError);
    const onClose = () => {
      target.removeListener('finish', onFinish);
      unpipe();
    };
    const onFinish = () => {
      target.removeListener('close', onClose);
      unpipe();
    };
    target.once('close', onClose);
    target.once('finish', onFinish);
    const onUnpipe = (from, info) => {
      if (from !== source || info?.hasUnpiped) return;
      if (info) info.hasUnpiped = true;
      target.removeListener('close', onClose);
      target.removeListener('finish', onFinish);
      target.removeListener('error', onError);
      target.removeListener('unpipe', onUnpipe);
      if (onDrain) target.removeListener('drain', onDrain);
      source.removeListener('end', last);
      source.removeListener('data', onData);
      if (onDrain && state.awaitDrainWriters.has(target)) onDrain();
    };
    target.on('unpipe', onUnpipe);
    target.emit('pipe', source);
    if (target.writableNeedDrain === true) waitForDrain();
    else if (!state.flowing) source.resume();
    return target;
  },
  unpipe(target) {
    const state: ReadableState = this._readableState;
    const removed =
      target === undefined ? state.pipes : state.pipes.filter((own) => own === target).slice(0, 1);
    if (removed.length === 0) return this;
    if (target === undefined) state.pipes = [];
    else state.pipes.splice(state.pipes.indexOf(target), 1);
    if (state.pipes.length === 0) this.pause();
    for (const own of removed) own.emit('unpipe', this, { hasUnpiped: false });
    return this;
  },
  on(event, listener) {
    Stream.prototype.on.call(this, event, listener);
    const state: ReadableState = this._readableState;
    if (event === 'data') {
      state.readableListening = this.listenerCount('readable') > 0;
      if (state.flowing !== false) this.resume();
    } else if (event === 'readable' && !state.endEmitted && !state.readableListening) {
      state.readableListening = true;
      state.needReadable = true;
      state.flowing = false;
      state.emittedReadable = false;
      if (state.length > 0) emitReadable(this, state);
      else if (!state.reading) process.nextTick(() => this.read(0));
    }
    return this;
  },
  removeListener(event, listener) {
    Stream.prototype.removeListener.call(this, event, listener);
    if (event === 'readable') process.nextTick(updateListening, this);
    return this;
  },
  removeAllListeners(...args) {
    Stream.prototype.removeAllListeners.apply(this, args);
    if (args.length === 0 || args[0] === 'readable') process.nextTick(updateListening, this);
    return this;
  },
  resume() {
    const state: ReadableState = this._readableState;
    if (!state.flowing) {
      state.flowing = !state.readableListening;
      if (!state.resumeScheduled) {
        state.resumeScheduled = true;
        process.nextTick(resumeNow, this, state);
      }
    }
    state.isPaused = false;
    return this;
  },
  pause() {
    const state: ReadableState = this._readableState;
    if (state.flowing !== false) {
      state.flowing = false;
      this.emit('pause');
    }
    state.isPaused = true;
    return this;
  },
  wrap(stream) {
    let isPaused = false;
    stream.on('data', (chunk) => {
      if (!this.push(chunk) && stream.pause) {
        isPaused = true;
        stream.pause();
      }
    });
    stream.on('end', () => this.push(null));
    stream.on('error', (error) => fail(this, error));
    stream.on('close', () => this.destroy());
    stream.on('destroy', () => this.destroy());
    this._read = () => {
      if (isPaused && stream.resume) {
        isPaused = false;
        stream.resume();
      }
    };
    return this;
  },
  iterator(options) {
    return iterate(this, options);
  },
  [Symbol.asyncIterator]() {
    return iterate(this);
  },
  async [Symbol.asyncDispose]() {
    const error = this.readableEnded ? null : new AbortError();
    this.destroy(error);
    await new Promise((resolve, reject) => {
      finished(this, (reason) => (reason && reason !== error ? reject(reason) : resolve()));
    });
  },
  get readable() {
    const state: ReadableState = this._readableState;
    return (
      Boolean(state) &&
      state.readable !== false &&
      !state.destroyed &&
      !state.errorEmitted &&
      !state.endEmitted
    );
  },
  set readable(value) {
    if (this._readableState) this._readableState.readable = Boolean(value);
  },
  get readableDidRead() {
    return this._readableState.dataEmitted;
  },
  get readableAborted() {
    const state: ReadableState = this._readableState;
    return (
      state.readable !== false &&
      (state.destroyed || Boolean(state.errored)) &&
      !state.endEmitted
    );
  },
  get readableHighWaterMark() {
    return this._readableState.highWaterMark;
  },
  get readableBuffer() {
    return this._readableState?.buffer;
  },
  get readableFlowing() {
    return this._readableState.flowing;
  },
  set readableFlowing(value) {
    if (this._readableState) this._readableState.flowing = value == null ? null : Boolean(value);
  },
  get readableLength() {
    return this._readableState.length;
  },
  get readableObjectMode() {
    return this._readableState ? this._readableState.objectMode : false;
  },
  get readableEncoding() {
    return this._readableState ? this._readableState.encoding : null;
  },
  get errored() {
    return this._readableState ? this._readableState.errored : null;
  },
  get closed() {
    return this._readableState ? this._readableState.closed : false;
  },
  get destroyed() {
    return this._readableState ? this._readableState.destroyed : false;
  },
  set destroyed(value) {
    if (this._readableState) this._readableState.destroyed = Boolean(value);
  },
  get readableEnded() {
    return this._readableState ? this._readableState.endEmitted : false;
  },
});
Readable.prototype.addListener = Readable.prototype.on;
Readable.prototype.off = Readable.prototype.removeListener;

async function* iterate(stream, options) {
  let wake = nop;
  let error;
  const onReadable = () => {
    wake();
    wake = nop;
  };
  stream.on('readable', onReadable);
  const forget = finished(stream, { writable: false }, (reason) => {
    error = reason ?? null;
    onReadable();
  });
  try {
    while (true) {
      const chunk = stream.destroyed ? null : stream.read();
      if (chunk !== null) yield chunk;
      else if (error) throw error;
      else if (error === null) return;
      else await new Promise((resolve) => (wake = resolve));
    }
  } catch (reason) {
    error = reason;
    throw reason;
  } finally {
    const isLeft = error || options?.destroyOnReturn !== false;
    if (isLeft && (error === undefined || stream._readableState.autoDestroy)) {
      stream.destroy(null);
    } else {
      stream.off('readable', onReadable);
      forget();
    }
  }
}

function from(iterable, options) {
  if (typeof iterable === 'string' || iterable instanceof Buffer) {
    return new Readable({
      objectMode: true,
      ...options,
      read() {
        this.push(iterable);
        this.push(null);
      },
    });
  }
  const isAsync = Boolean(iterable?.[Symbol.asyncIterator]);
  if (!isAsync && !iterable?.[Symbol.iterator]) {
    throw invalidArgumentType('iterable', 'an instance of Iterable', iterable);
  }
  const iterator = isAsync ? iterable[Symbol.asyncIterator]() : iterable[Symbol.iterator]();
  const readable = new Readable({ objectMode: true, highWaterMark: 1, ...options });
  let isReading = false;
  const next = async () => {
    try {
      while (true) {
        const { value, done } = isAsync ? await iterator.next() : iterator.next();
        if (done) {
          readable.push(null);
          return;
        }
        const chunk = typeof value?.then === 'function' ? await value : value;
        if (chunk === null) {
          isReading = false;
          throw codedError(TypeError, 'ERR_STREAM_NULL_VALUES', 'May not write null values to stream');
        }
        if (!readable.push(chunk)) {
          isReading = false;
          return;
        }
      }
    } catch (error) {
      readable.destroy(error);
    }
  };
  readable._read = () => {
    if (isReading) return;
    isReading = true;
    next();
  };
  readable._destroy = (error, callback) => {
    const close = async () => {
      if (error && typeof iterator.throw === 'function') {
        const { value, done } = await iterator.throw(error);
        await value;
        if (done) return;
      }
      if (typeof iterator.return === 'function') await (await iterator.return()).value;
    };
    close().then(
      () => process.nextTick(callback, error),
      (reason) => process.nextTick(callback, reason || error),
    );
  };
  return readable;
}
Readable.from = from;
Readable.ReadableState = ReadableState;

// The operators of readable streams

function checkOptions(options) {
  if (options != null && typeof options !== 'object') {
    throw invalidArgumentType('options', 'of type object', options);
  }
  const { signal, concurrency = 1 } = options ?? {};
  const count = Math.floor(concurrency);
  if (!(count >= 1)) {
    throw outOfRange('options.concurrency', '>= 1 && <= 9007199254740991', concurrency);
  }
  return { signal, concurrency: count };
}

function checkCount(value) {
  const number = Number(value);
  if (Number.isNaN(number)) return 0;
  if (number < 0) throw outOfRange('number', '>= 0', number);
  return Math.floor(number);
}

const aborted = (signal) => new AbortError(undefined, { cause: signal.reason });

async function* chunksOf(stream, signal) {
  if (signal?.aborted) throw aborted(signal);
  for await (const chunk of stream) {
    if (signal?.aborted) throw aborted(signal);
    yield chunk;
  }
}

/** The results of `callback` in the order of the chunks, at most `concurrency` calls at once. */
async function* mapped(stream, callback, { signal, concurrency }) {
  const controller = typeof AbortController === 'function' ? new AbortController() : undefined;
  const own = { signal: controller?.signal ?? signal };
  const running = [];
  try {
    for await (const chunk of chunksOf(stream, signal)) {
      const result = (async () => callback(chunk, own))();
      result.catch(() => {});
      running.push(result);
      if (running.length >= concurrency) yield await running.shift();
    }
    while (running.length > 0) yield await running.shift();
  } finally {
    controller?.abort();
  }
}

/** The chunks for which `callback` returns something true. */
async function* matching(stream, callback, options) {
  const test = async (chunk, own) => [chunk, await callback(chunk, own)];
  for await (const [chunk, isMatch] of mapped(stream, test, options)) if (isMatch) yield chunk;
}

async function* flattened(stream, callback, options) {
  for await (const values of mapped(stream, callback, options)) yield* values;
}

async function* dropped(stream, count, signal) {
  let left = count;
  for await (const chunk of chunksOf(stream, signal)) if (left-- <= 0) yield chunk;
}

async function* taken(stream, count, signal) {
  let left = count;
  if (left <= 0) return;
  for await (const chunk of chunksOf(stream, signal)) {
    yield chunk;
    if (--left <= 0) return;
  }
}

defineAll(Readable.prototype, {
  map(callback, options) {
    checkFunction(callback, 'fn');
    return from(mapped(this, callback, checkOptions(options)));
  },
  filter(callback, options) {
    checkFunction(callback, 'fn');
    return from(matching(this, callback, checkOptions(options)));
  },
  flatMap(callback, options) {
    checkFunction(callback, 'fn');
    return from(flattened(this, callback, checkOptions(options)));
  },
  drop(count, options) {
    const { signal } = checkOptions(options);
    return from(dropped(this, checkCount(count), signal));
  },
  take(count, options) {
    const { signal } = checkOptions(options);
    return from(taken(this, checkCount(count), signal));
  },
  async forEach(callback, options) {
    checkFunction(callback, 'fn');
    for await (const _ of mapped(this, callback, checkOptions(options)));
  },
  async toArray(options) {
    const { signal } = checkOptions(options);
    const all = [];
    for await (const chunk of chunksOf(this, signal)) all.push(chunk);
    return all;
  },
  async some(callback, options) {
    checkFunction(callback, 'fn');
    for await (const _ of matching(this, callback, checkOptions(options))) return true;
    return false;
  },
  async every(callback, options) {
    checkFunction(callback, 'fn');
    const fails = async (chunk, own) => !(await callback(chunk, own));
    for await (const _ of matching(this, fails, checkOptions(options))) return false;
    return true;
  },
  async find(callback, options) {
    checkFunction(callback, 'fn');
    for await (const chunk of matching(this, callback, checkOptions(options))) return chunk;
    return undefined;
  },
  async reduce(callback, ...rest) {
    checkFunction(callback, 'reducer');
    let isEmpty = rest.length === 0;
    let [value] = rest;
    const { signal } = checkOptions(rest[1]);
    for await (const chunk of chunksOf(this, signal)) {
      value = isEmpty ? chunk : await callback(value, chunk, { signal });
      isEmpty = false;
    }
    if (isEmpty) {
      throw codedError(TypeError, 'ERR_MISSING_ARGS', 'Reduce of an empty stream requires an initial value');
    }
    return value;
  },
});

// Writable

class WritableState {
  constructor(options, isDuplex) {
    this.objectMode = Boolean(options?.objectMode || (isDuplex && options?.writableObjectMode));
    this.highWaterMark = Number(
      options ? highWaterMark(options, 'writableHighWaterMark', isDuplex, this.objectMode) : defaultHighWaterMark,
    );
    this.finalCalled = false;
    this.needDrain = false;
    this.ending = false;
    this.ended = false;
    this.finished = false;
    this.prefinished = false;
    this.destroyed = false;
    this.decodeStrings = options?.decodeStrings !== false;
    this.defaultEncoding = options?.defaultEncoding || 'utf8';
    this.length = 0;
    this.writing = false;
    this.corked = 0;
    this.sync = true;
    this.isFlushing = false;
    this.writeCallback = null;
    this.writeLength = 0;
    this.afterWrite = null;
    this.buffered = [];
    this.constructed = true;
    this.pendingCallbacks = 0;
    this.errored = null;
    this.errorEmitted = false;
    this.emitClose = options?.emitClose !== false;
    this.autoDestroy = options?.autoDestroy !== false;
    this.closed = false;
    this.closeEmitted = false;
    this.writable = true;
  }

  /** What waits for the end of the stream. */
  #waiting = [];

  whenFinished(callback) {
    this.#waiting.push(callback);
  }

  get isAwaited() {
    return this.#waiting.length > 0;
  }

  callFinished(error) {
    for (const callback of this.#waiting.splice(0)) callback(error);
  }
}

export function Writable(options) {
  const isDuplex = this instanceof Duplex;
  if (!isDuplex && !Function.prototype[Symbol.hasInstance].call(Writable, this)) {
    return new Writable(options);
  }
  this._writableState = new WritableState(options, isDuplex);
  if (options) {
    if (typeof options.write === 'function') this._write = options.write;
    if (typeof options.writev === 'function') this._writev = options.writev;
    if (typeof options.destroy === 'function') this._destroy = options.destroy;
    if (typeof options.final === 'function') this._final = options.final;
    if (typeof options.construct === 'function') this._construct = options.construct;
    if (options.signal) addAbortSignal(options.signal, this);
  }
  Stream.call(this, options);
  construct(this, () => {
    const state: WritableState = this._writableState;
    if (!state.writing) flushBuffered(this, state);
    maybeFinish(this, state);
  });
}
inherit(Writable, Stream);
Object.defineProperty(Writable, Symbol.hasInstance, {
  value: function (value) {
    if (Function.prototype[Symbol.hasInstance].call(this, value)) return true;
    return this === Writable && value?._writableState instanceof WritableState;
  },
});

function write(stream, data, encodingOrCallback, onWritten) {
  const state: WritableState = stream._writableState;
  let callback = onWritten;
  let encoding = encodingOrCallback;
  if (typeof encoding === 'function') {
    callback = encoding;
    encoding = undefined;
  }
  if (!encoding) encoding = state.defaultEncoding;
  else if (encoding !== 'buffer' && !Buffer.isEncoding(encoding)) {
    throw codedError(TypeError, 'ERR_UNKNOWN_ENCODING', `Unknown encoding: ${encoding}`);
  }
  if (typeof callback !== 'function') callback = nop;
  let chunk = data;
  if (chunk === null) {
    throw codedError(TypeError, 'ERR_STREAM_NULL_VALUES', 'May not write null values to stream');
  }
  if (!state.objectMode) {
    if (typeof chunk === 'string') {
      if (state.decodeStrings) {
        chunk = Buffer.from(chunk, encoding);
        encoding = 'buffer';
      }
    } else if (chunk instanceof Uint8Array) {
      if (!(chunk instanceof Buffer)) {
        chunk = Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
      }
      encoding = 'buffer';
    } else {
      const expected = 'of type string or an instance of Buffer, TypedArray, or DataView';
      throw invalidArgumentType('chunk', expected, chunk);
    }
  }
  let error;
  if (state.ending) error = codedError(Error, 'ERR_STREAM_WRITE_AFTER_END', 'write after end');
  else if (state.destroyed) error = destroyedError('write');
  if (error) {
    process.nextTick(callback, error);
    fail(stream, error, true);
    return error;
  }
  state.pendingCallbacks++;
  const length = state.objectMode ? 1 : Number(chunk.length);
  state.length += length;
  const hasRoom = state.length < state.highWaterMark;
  if (!hasRoom) state.needDrain = true;
  if (state.writing || state.corked || state.errored || !state.constructed) {
    state.buffered.push({ chunk, encoding, callback });
  } else {
    state.writeLength = length;
    state.writeCallback = callback;
    state.writing = true;
    state.sync = true;
    stream._write(chunk, encoding, (reason) => onWrite(stream, state, reason));
    state.sync = false;
  }
  return hasRoom && !state.errored && !state.destroyed;
}

function onWrite(stream, state: WritableState, error) {
  const callback = state.writeCallback;
  if (typeof callback !== 'function') {
    fail(stream, codedError(Error, 'ERR_MULTIPLE_CALLBACK', 'Callback called multiple times'));
    return;
  }
  const { sync } = state;
  state.writing = false;
  state.writeCallback = null;
  state.length -= state.writeLength;
  state.writeLength = 0;
  if (error) {
    if (!state.errored) state.errored = error;
    const readable: ReadableState = stream._readableState;
    if (readable && !readable.errored) readable.errored = error;
    if (sync) process.nextTick(onWriteError, stream, state, error, callback);
    else onWriteError(stream, state, error, callback);
    return;
  }
  if (state.buffered.length > 0) flushBuffered(stream, state);
  if (!sync) {
    afterWrite(stream, state, 1, callback);
    return;
  }
  // Writes that finish at once share a tick.
  const pending = state.afterWrite;
  if (pending !== null && pending.callback === callback) {
    pending.count++;
    return;
  }
  const own = { count: 1, callback };
  state.afterWrite = own;
  process.nextTick(() => {
    if (state.afterWrite === own) state.afterWrite = null;
    afterWrite(stream, state, own.count, callback);
  });
}

function afterWrite(stream, state: WritableState, count: number, callback) {
  const isDrained = !state.ending && !stream.destroyed && state.length === 0 && state.needDrain;
  if (isDrained) {
    state.needDrain = false;
    stream.emit('drain');
  }
  for (let i = 0; i < count; i++) {
    state.pendingCallbacks--;
    callback(null);
  }
  if (state.destroyed) failBuffered(state);
  maybeFinish(stream, state);
}

function onWriteError(stream, state: WritableState, error, callback) {
  state.pendingCallbacks--;
  callback(error);
  failBuffered(state);
  fail(stream, error);
}

/** Tells everything that waits that it won't happen. */
function failBuffered(state: WritableState) {
  if (state.writing) return;
  for (const { chunk, callback } of state.buffered.splice(0)) {
    const length = state.objectMode ? 1 : Number(chunk.length);
    state.length -= length;
    callback(state.errored ?? destroyedError('write'));
  }
  callFinished(state, state.errored ?? destroyedError('end'));
}

function callFinished(state: WritableState, error) {
  state.callFinished(error);
}

function flushBuffered(stream, state: WritableState) {
  if (state.corked || state.isFlushing || state.destroyed || !state.constructed) return;
  const { buffered } = state;
  if (buffered.length === 0) return;
  state.isFlushing = true;
  if (buffered.length > 1 && stream._writev) {
    const chunks = buffered.splice(0);
    state.pendingCallbacks -= chunks.length - 1;
    const { length } = state;
    state.writeLength = length;
    state.writeCallback = (error) => {
      for (const { callback } of chunks) callback(error);
    };
    chunks.allBuffers = chunks.every(({ encoding }) => encoding === 'buffer');
    state.writing = true;
    state.sync = true;
    stream._writev(chunks, (error) => onWrite(stream, state, error));
    state.sync = false;
  } else {
    while (buffered.length > 0 && !state.writing) {
      const { chunk, encoding, callback } = buffered.shift();
      const length = state.objectMode ? 1 : Number(chunk.length);
      state.writeLength = length;
      state.writeCallback = callback;
      state.writing = true;
      state.sync = true;
      stream._write(chunk, encoding, (error) => onWrite(stream, state, error));
      state.sync = false;
    }
  }
  state.isFlushing = false;
}

const needsFinish = (state: WritableState) =>
  state.ending &&
  !state.destroyed &&
  state.constructed &&
  state.length === 0 &&
  !state.errored &&
  state.buffered.length === 0 &&
  !state.finished &&
  !state.writing &&
  !state.errorEmitted &&
  !state.closeEmitted;

function callFinal(stream, state: WritableState) {
  let isCalled = false;
  const onFinal = (error) => {
    if (isCalled) {
      fail(stream, error ?? codedError(Error, 'ERR_MULTIPLE_CALLBACK', 'Callback called multiple times'));
      return;
    }
    isCalled = true;
    state.pendingCallbacks--;
    if (error) {
      callFinished(state, error);
      fail(stream, error, state.sync);
    } else if (needsFinish(state)) {
      state.prefinished = true;
      stream.emit('prefinish');
      state.pendingCallbacks++;
      process.nextTick(finish, stream, state);
    }
  };
  state.sync = true;
  state.pendingCallbacks++;
  try {
    stream._final(onFinal);
  } catch (error) {
    onFinal(error);
  }
  state.sync = false;
}

function maybeFinish(stream, state: WritableState, isSync) {
  if (!needsFinish(state)) return;
  if (!state.prefinished && !state.finalCalled) {
    if (typeof stream._final === 'function' && !state.destroyed) {
      state.finalCalled = true;
      callFinal(stream, state);
    } else {
      state.prefinished = true;
      stream.emit('prefinish');
    }
  }
  if (state.pendingCallbacks !== 0) return;
  if (isSync) {
    state.pendingCallbacks++;
    process.nextTick(() => {
      if (needsFinish(state)) finish(stream, state);
      else state.pendingCallbacks--;
    });
  } else if (needsFinish(state)) {
    state.pendingCallbacks++;
    finish(stream, state);
  }
}

function finish(stream, state: WritableState) {
  state.pendingCallbacks--;
  state.finished = true;
  callFinished(state, null);
  stream.emit('finish');
  if (!state.autoDestroy) return;
  const readable: ReadableState = stream._readableState;
  const isDone =
    !readable || (readable.autoDestroy && (readable.endEmitted || readable.readable === false));
  if (isDone) stream.destroy();
}

function end(stream, data, encodingOrCallback, onEnded) {
  const state: WritableState = stream._writableState;
  let [chunk, encoding, callback] = [data, encodingOrCallback, onEnded];
  if (typeof chunk === 'function') [chunk, encoding, callback] = [undefined, undefined, chunk];
  else if (typeof encoding === 'function') [encoding, callback] = [undefined, encoding];
  let error;
  if (chunk != null) {
    const result = write(stream, chunk, encoding);
    if (result instanceof Error) error = result;
  }
  if (state.corked) {
    state.corked = 1;
    stream.uncork();
  }
  if (error === undefined && !state.errored && !state.ending) {
    state.ending = true;
    maybeFinish(stream, state, true);
    state.ended = true;
  } else if (state.finished) {
    error = codedError(
      Error,
      'ERR_STREAM_ALREADY_FINISHED',
      'Cannot call end after a stream was finished',
    );
  } else if (state.destroyed) error = destroyedError('end');
  if (typeof callback === 'function') {
    if (error) process.nextTick(callback, error);
    else if (state.finished) process.nextTick(callback, null);
    else state.whenFinished(callback);
  }
  return stream;
}

const writableMembers = {
  write(chunk, encoding, callback) {
    return write(this, chunk, encoding, callback) === true;
  },
  end(chunk, encoding, callback) {
    return end(this, chunk, encoding, callback);
  },
  cork() {
    const state: WritableState = this._writableState;
    state.corked++;
  },
  uncork() {
    const state: WritableState = this._writableState;
    if (state.corked === 0) return;
    state.corked--;
    if (!state.writing) flushBuffered(this, state);
  },
  setDefaultEncoding(encoding) {
    const name = typeof encoding === 'string' ? encoding.toLowerCase() : encoding;
    if (!Buffer.isEncoding(name)) {
      throw codedError(TypeError, 'ERR_UNKNOWN_ENCODING', `Unknown encoding: ${encoding}`);
    }
    this._writableState.defaultEncoding = name;
    return this;
  },
  _write(chunk, encoding, callback) {
    if (!this._writev) throw notImplemented('_write()');
    this._writev([{ chunk, encoding }], callback);
  },
  get writable() {
    const state: WritableState = this._writableState;
    return (
      Boolean(state) &&
      state.writable !== false &&
      !state.destroyed &&
      !state.errored &&
      !state.ending &&
      !state.ended
    );
  },
  set writable(value) {
    if (this._writableState) this._writableState.writable = Boolean(value);
  },
  get writableFinished() {
    return this._writableState ? this._writableState.finished : false;
  },
  get writableObjectMode() {
    return this._writableState ? this._writableState.objectMode : false;
  },
  get writableBuffer() {
    return this._writableState?.buffered;
  },
  get writableEnded() {
    return this._writableState ? this._writableState.ending : false;
  },
  get writableNeedDrain() {
    const state: WritableState = this._writableState;
    return state ? !state.destroyed && !state.ending && state.needDrain : false;
  },
  get writableHighWaterMark() {
    return this._writableState?.highWaterMark;
  },
  get writableCorked() {
    return this._writableState ? this._writableState.corked : 0;
  },
  get writableLength() {
    return this._writableState?.length;
  },
  get writableAborted() {
    const state: WritableState = this._writableState;
    return (
      state.writable !== false && (state.destroyed || Boolean(state.errored)) && !state.finished
    );
  },
};

function destroyWritable(error, callback) {
  const state: WritableState = this._writableState;
  if (!state.destroyed && (state.buffered.length > 0 || state.isAwaited)) {
    process.nextTick(failBuffered, state);
  }
  return destroy.call(this, error, callback);
}

defineAll(Writable.prototype, writableMembers);
defineAll(Writable.prototype, {
  _writev: null,
  destroy: destroyWritable,
  _destroy(error, callback) {
    callback(error);
  },
  [EventEmitter.captureRejectionSymbol](error) {
    this.destroy(error);
  },
  async [Symbol.asyncDispose]() {
    if (!this.destroyed) this.destroy(this.writableFinished ? null : new AbortError());
    await new Promise((resolve, reject) => {
      finished(this, (error) => (error && error.name !== 'AbortError' ? reject(error) : resolve()));
    });
  },
  pipe() {
    fail(this, codedError(Error, 'ERR_STREAM_CANNOT_PIPE', 'Cannot pipe, not readable'));
  },
  get errored() {
    return this._writableState ? this._writableState.errored : null;
  },
  get closed() {
    return this._writableState ? this._writableState.closed : false;
  },
  get destroyed() {
    return this._writableState ? this._writableState.destroyed : false;
  },
  set destroyed(value) {
    if (this._writableState) this._writableState.destroyed = Boolean(value);
  },
});
Writable.WritableState = WritableState;

// Duplex, Transform and PassThrough

export function Duplex(options) {
  if (!(this instanceof Duplex)) return new Duplex(options);
  this.allowHalfOpen = options?.allowHalfOpen !== false;
  this._readableState = new ReadableState(options, true);
  this._writableState = new WritableState(options, true);
  if (options) {
    if (options.readable === false) {
      this._readableState.readable = false;
      this._readableState.ended = true;
      this._readableState.endEmitted = true;
    }
    if (options.writable === false) {
      this._writableState.writable = false;
      this._writableState.ending = true;
      this._writableState.ended = true;
      this._writableState.finished = true;
    }
    for (const name of ['read', 'write', 'writev', 'destroy', 'final', 'construct']) {
      if (typeof options[name] === 'function') this[`_${name}`] = options[name];
    }
    if (options.signal) addAbortSignal(options.signal, this);
  }
  Stream.call(this, options);
  construct(this, () => {
    if (this._readableState.needReadable) readMore(this, this._readableState);
    const state: WritableState = this._writableState;
    if (!state.writing) flushBuffered(this, state);
    maybeFinish(this, state);
  });
}
inherit(Duplex, Readable);
defineAll(Duplex.prototype, writableMembers);
defineAll(Duplex.prototype, {
  _writev: null,
  destroy: destroyWritable,
  get closed() {
    return this._readableState.closed && this._writableState.closed;
  },
  get destroyed() {
    return this._readableState?.destroyed === true && this._writableState?.destroyed === true;
  },
  set destroyed(value) {
    if (this._readableState && this._writableState) {
      this._readableState.destroyed = Boolean(value);
      this._writableState.destroyed = Boolean(value);
    }
  },
});

const kCallback = Symbol('kCallback');

export function Transform(options) {
  if (!(this instanceof Transform)) return new Transform(options);
  const mark = options?.readableHighWaterMark ?? options?.highWaterMark;
  Duplex.call(this, mark === 0 ? { ...options, writableHighWaterMark: options.writableHighWaterMark || 0 } : options);
  // It reads only once it has written.
  this._readableState.sync = false;
  this[kCallback] = null;
  if (typeof options?.transform === 'function') this._transform = options.transform;
  if (typeof options?.flush === 'function') this._flush = options.flush;
  this.on('prefinish', () => {
    if (this._final !== finalTransform) finalTransform.call(this);
  });
}
inherit(Transform, Duplex);

function finalTransform(callback) {
  if (typeof this._flush === 'function' && !this.destroyed) {
    this._flush((error, data) => {
      if (error) {
        if (callback) callback(error);
        else this.destroy(error);
        return;
      }
      if (data != null) this.push(data);
      this.push(null);
      callback?.();
    });
  } else {
    this.push(null);
    callback?.();
  }
}

defineAll(Transform.prototype, {
  _final: finalTransform,
  _transform() {
    throw notImplemented('_transform()');
  },
  _write(chunk, encoding, callback) {
    const r: ReadableState = this._readableState;
    const { length } = r;
    this._transform(chunk, encoding, (error, value) => {
      if (error) {
        callback(error);
        return;
      }
      if (value != null) this.push(value);
      if (this._writableState.ended || length === r.length || r.length < r.highWaterMark) callback();
      else this[kCallback] = callback;
    });
  },
  _read() {
    const callback = this[kCallback];
    if (!callback) return;
    this[kCallback] = null;
    callback();
  },
});

export function PassThrough(options) {
  if (!(this instanceof PassThrough)) return new PassThrough(options);
  Transform.call(this, options);
}
inherit(PassThrough, Transform);
PassThrough.prototype._transform = function (chunk, encoding, callback) {
  callback(null, chunk);
};

// finished, pipeline and the rest

const isStream = (value) =>
  Boolean(value) &&
  typeof value.on === 'function' &&
  Boolean(value._readableState || value._writableState || typeof value.write === 'function' || typeof value.pipe === 'function');

/** Whether nothing is left in one side of a stream, also when it didn't say so yet. */
const isDone = (state, isTold) => isTold || (state.ended && state.length === 0);

/** Calls back once a stream has ended, finished or failed. Returns what undoes it. */
export function finished(stream, options, callback) {
  let own = options ?? {};
  let done = callback;
  if (typeof options === 'function') [own, done] = [{}, options];
  checkFunction(done, 'callback');
  const web = provided('streams/web');
  if (web?.isReadableStream(stream) || web?.isWritableStream(stream)) return web.finished(stream, own, done);
  if (!isStream(stream)) {
    throw invalidArgumentType('stream', 'an instance of ReadableStream, WritableStream, or Stream', stream);
  }
  // The stream may be of another library.
  const { _readableState: r, _writableState: w } = stream;
  const isReadable = own.readable ?? Boolean(r && r.readable !== false && stream.readable !== undefined && typeof stream.read === 'function');
  const isWritable = own.writable ?? Boolean((w && w.writable !== false) || (!w && typeof stream.write === 'function'));
  let isCalled = false;
  const call = (error) => {
    if (isCalled) return;
    isCalled = true;
    done.call(stream, error);
  };
  let isEnded = r ? r.endEmitted : !isReadable;
  let isFinished = stream.writableFinished ?? !isWritable;
  const willClose =
    (r?.autoDestroy && r.emitClose && !r.closed) ||
    (w?.autoDestroy && w.emitClose && !w.closed);
  let closesAfter = Boolean(willClose) && isReadable === Boolean(r && r.readable !== false) &&
    isWritable === Boolean(w && w.writable !== false);
  const onFinish = () => {
    isFinished = true;
    if (stream.destroyed) closesAfter = false;
    if (closesAfter && (!stream.writable || isReadable)) return;
    if (!isReadable || isEnded) call();
  };
  const onEnd = () => {
    isEnded = true;
    if (stream.destroyed) closesAfter = false;
    if (closesAfter && (!stream.readable || isWritable)) return;
    if (!isWritable || isFinished) call();
  };
  const onError = (error) => call(error);
  const onClose = () => {
    const errored = w?.errored || r?.errored;
    if (errored && typeof errored !== 'boolean') return call(errored);
    if (isReadable && !isEnded && !(r && isDone(r, r.endEmitted))) return call(prematureClose());
    if (isWritable && !isFinished && !(w ? isDone(w, w.finished) : stream.writableFinished)) {
      return call(prematureClose());
    }
    return call();
  };
  stream.on('end', onEnd);
  stream.on('finish', onFinish);
  if (own.error !== false) stream.on('error', onError);
  stream.on('close', onClose);
  if (r?.closed || w?.closed || stream.closed === true) process.nextTick(onClose);
  else if (w?.errorEmitted || r?.errorEmitted) {
    if (!closesAfter) process.nextTick(onClose);
  } else if ((!isReadable || isEnded) && (!isWritable || isFinished) && !closesAfter) {
    process.nextTick(onClose);
  }
  const forget = () => {
    isCalled = true;
    stream.removeListener('end', onEnd);
    stream.removeListener('finish', onFinish);
    stream.removeListener('error', onError);
    stream.removeListener('close', onClose);
  };
  if (own.signal) {
    const { signal } = own;
    const onAbort = () => call(new AbortError(undefined, { cause: signal.reason }));
    if (signal.aborted) process.nextTick(onAbort);
    else signal.addEventListener('abort', onAbort, { once: true });
  }
  return forget;
}

/** Writes what an iterable has to a stream. */
async function pump(iterable, target, isLast, options, callback) {
  let error;
  let wake = nop;
  const onDrain = () => wake();
  target.on('drain', onDrain);
  const forget = finished(target, { readable: false }, (reason) => {
    error = reason;
    wake();
  });
  const wait = () =>
    new Promise((resolve, reject) => {
      wake = () => (error ? reject(error) : resolve());
      if (error) reject(error);
    });
  try {
    if (target.writableNeedDrain) await wait();
    for await (const chunk of iterable) if (!target.write(chunk)) await wait();
    if (!isLast || options.end !== false) {
      target.end();
      if (!target.writableFinished) await new Promise((resolve, reject) => {
        finished(target, { readable: false }, (reason) => (reason ? reject(reason) : resolve()));
      });
    }
    callback();
  } catch (reason) {
    callback(error ?? reason);
  } finally {
    forget();
    target.off('drain', onDrain);
  }
}

/** Pipes streams, iterables and functions between them into each other. */
export function pipeline(...args) {
  const callback = args.pop();
  checkFunction(callback, 'streams[stream.length - 1]');
  return connect(args.length === 1 && Array.isArray(args[0]) ? args[0] : args, {}, callback);
}

function connect(streams, options, callback) {
  if (streams.length < 2) {
    throw codedError(TypeError, 'ERR_MISSING_ARGS', 'The "streams" argument must be specified');
  }
  const { signal } = options;
  const all = [];
  let error;
  let value;
  let count = 0;
  let isDone = false;
  const finishOne = (reason) => {
    count--;
    if (reason && (!error || error.code === 'ERR_STREAM_PREMATURE_CLOSE')) error = reason;
    if (reason) {
      for (const stream of all) {
        if (!(stream.writableFinished && !stream.readable) && !stream.destroyed) stream.destroy(reason);
      }
    }
    if (count > 0 || isDone) return;
    isDone = true;
    signal?.removeEventListener('abort', abort);
    process.nextTick(callback, error, value);
  };
  const abort = () => {
    count++;
    finishOne(new AbortError(undefined, { cause: signal.reason }));
  };
  const watch = (stream, isReading, isWriting) => {
    all.push(stream);
    count++;
    finished(stream, { readable: isReading, writable: isWriting }, (reason) => {
      if (reason?.code === 'ERR_STREAM_PREMATURE_CLOSE' && isReading && stream._readableState?.ended && !stream._readableState.errored) {
        stream.once('end', () => finishOne()).once('error', finishOne);
        return;
      }
      finishOne(reason);
    });
  };
  // Held until everything is connected.
  count++;
  let source;
  const web = provided('streams/web');
  const sourceToRead = () => (web?.isTransformStream(source) ? source.readable : source);
  streams.forEach((stream, i) => {
    const isLast = i === streams.length - 1;
    if (isStream(stream)) {
      const doesEnd = !isLast || options.end !== false;
      if (doesEnd) watch(stream, !isLast, i > 0);
      if (i === 0) source = stream;
      else {
        if (isStream(source) && typeof source.pipe === 'function') {
          source.pipe(stream, { end: false });
          if (doesEnd) {
            const endTarget = () => stream.end();
            if (source.readableEnded) process.nextTick(endTarget);
            else source.once('end', endTarget);
          }
        } else {
          count++;
          pump(sourceToRead(), stream, isLast, options, finishOne);
        }
        source = stream;
      }
      return;
    }
    if (web?.isWebStream(stream) && (i > 0 || web.isTransformStream(stream))) {
      if (i > 0) {
        count++;
        web.pumpToWeb(isStream(source) ? iterate(source) : sourceToRead(), stream, !isLast || options.end !== false, finishOne);
      }
      source = stream;
      return;
    }
    if (typeof stream !== 'function') {
      if (i > 0 || (!stream?.[Symbol.iterator] && !stream?.[Symbol.asyncIterator])) {
        throw invalidArgumentType(`streams[${i}]`, 'an instance of Stream, Iterable, or AsyncIterable or of type function', stream);
      }
      source = stream;
      return;
    }
    const result = i === 0 ? stream({ signal }) : stream(isStream(source) ? iterate(source) : sourceToRead(), { signal });
    if (!isLast) {
      source = result;
      return;
    }
    const output = new PassThrough({ objectMode: true });
    if (typeof result?.then === 'function') {
      count++;
      result.then(
        (own) => {
          value = own;
          if (own != null) output.write(own);
          output.end();
          process.nextTick(finishOne);
        },
        (reason) => {
          output.destroy(reason);
          process.nextTick(finishOne, reason);
        },
      );
    } else if (result?.[Symbol.asyncIterator] || result?.[Symbol.iterator]) {
      count++;
      pump(result, output, true, {}, finishOne);
    }
    source = output;
  });
  if (signal?.aborted) process.nextTick(abort);
  else signal?.addEventListener('abort', abort, { once: true });
  process.nextTick(finishOne);
  return source;
}

export function addAbortSignal(signal, stream) {
  const abort = () => stream.destroy(new AbortError(undefined, { cause: signal.reason }));
  if (signal.aborted) abort();
  else {
    signal.addEventListener('abort', abort, { once: true });
    finished(stream, () => signal.removeEventListener('abort', abort));
  }
  return stream;
}

// One of two streams, where each reads what is written to the other.
class DuplexSide extends Duplex {
  #other = null;
  #written = null;

  static pair(options) {
    const pair = [new DuplexSide(options), new DuplexSide(options)];
    pair[0].#other = pair[1];
    pair[1].#other = pair[0];
    return pair;
  }

  _read() {
    const written = this.#written;
    this.#written = null;
    written?.();
  }

  _write(chunk, encoding, callback) {
    if (chunk.length === 0) {
      process.nextTick(callback);
      return;
    }
    this.#other.push(chunk);
    this.#other.#written = callback;
  }

  _final(callback) {
    this.#other.on('end', callback);
    this.#other.push(null);
  }
}

export function duplexPair(options) {
  return DuplexSide.pair(options);
}

/** `fromWeb` and `toWeb`, if the program names one of them. */
const webAdapter = (Class, name, part) => ({
  [name]: (...args) => required('streams/web', `\`${Class.name}.${name}\``)[part](...args),
});
Object.assign(Readable, webAdapter(Readable, 'fromWeb', 'readableFromWeb'), webAdapter(Readable, 'toWeb', 'readableToWeb'));
Object.assign(Writable, webAdapter(Writable, 'fromWeb', 'writableFromWeb'), webAdapter(Writable, 'toWeb', 'writableToWeb'));
Object.assign(Duplex, webAdapter(Duplex, 'fromWeb', 'duplexFromWeb'), webAdapter(Duplex, 'toWeb', 'duplexToWeb'), {
  from: (body) => required('streams/duplexify', '`Duplex.from`').from(body),
});

export const compose = (...streams) => required('streams/duplexify', '`stream.compose`').compose(...streams);
defineAll(Readable.prototype, {
  compose(stream, options) {
    checkOptions(options);
    if (isStream(stream) && !stream.writable) throw invalidArgumentValue('stream', stream, 'must be writable');
    const composed = compose(this, stream);
    if (options?.signal) addAbortSignal(options.signal, composed);
    return composed;
  },
});

export const promises = {
  finished(stream, options) {
    return new Promise((resolve, reject) => {
      const forget = finished(stream, options ?? {}, (error) => {
        if (options?.cleanup) forget();
        if (error) reject(error);
        else resolve();
      });
    });
  },
  pipeline(...args) {
    const last = args.at(-1);
    const isOptions =
      last && typeof last === 'object' && !isStream(last) && !last[Symbol.iterator] && !last[Symbol.asyncIterator] &&
      !provided('streams/web')?.isWebStream(last);
    const options = isOptions ? args.pop() : {};
    return new Promise((resolve, reject) => {
      connect(args, options, (error, value) => (error ? reject(error) : resolve(value)));
    });
  },
};

/** Destroys a stream of any kind, which gets an `AbortError` if it wasn't finished. */
function destroyAny(stream, given) {
  if (!stream || isDestroyed(stream)) return;
  const isOver = stream.writableFinished !== false && stream.readableEnded !== false;
  const error = given || (isOver ? given : new AbortError());
  if (typeof stream.destroy === 'function') stream.destroy(error);
  else if (typeof stream.close === 'function') stream.close();
  else {
    process.nextTick(() => {
      if (error) stream.emit('error', error);
      stream.emit('close');
    });
  }
}

export function isDestroyed(stream) {
  if (!isStream(stream)) return null;
  return Boolean(stream.destroyed || (stream._writableState ?? stream._readableState)?.destroyed);
}

export function isWritable(stream) {
  if (typeof stream?.writable !== 'boolean') return null;
  return !isDestroyed(stream) && stream.writable && !stream.writableEnded;
}

export const _isArrayBufferView = ArrayBuffer.isView;
export const _isUint8Array = (value) => value?.[Symbol.toStringTag] === 'Uint8Array';
export const _uint8ArrayToBuffer = ({ buffer, byteLength, byteOffset }) =>
  Buffer.from(buffer, byteOffset, byteLength);

Readable.wrap = (source, options) =>
  new Readable({
    objectMode: source.readableObjectMode ?? source.objectMode ?? true,
    ...options,
    destroy(error, callback) {
      destroyAny(source, error);
      callback(error);
    },
  }).wrap(source);

export { destroyAny as destroy };

export function isDisturbed(stream) {
  return Boolean(stream.readableDidRead || stream.readableAborted);
}

export function isErrored(stream) {
  return Boolean(stream._readableState?.errored || stream._writableState?.errored);
}

export function isReadable(stream) {
  return stream && stream.readable != null ? stream.readable : null;
}

Object.assign(Stream, {
  _isArrayBufferView,
  _isUint8Array,
  _uint8ArrayToBuffer,
  destroy: destroyAny,
  Duplex,
  PassThrough,
  Readable,
  Stream,
  Transform,
  Writable,
  addAbortSignal,
  compose,
  duplexPair,
  finished,
  getDefaultHighWaterMark,
  isDestroyed,
  isDisturbed,
  isErrored,
  isReadable,
  isWritable,
  pipeline,
  promises,
  setDefaultHighWaterMark,
});

export default Stream;
