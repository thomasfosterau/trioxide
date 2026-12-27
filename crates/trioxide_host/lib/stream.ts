// node:stream

import { EventEmitter } from 'events';
import { Buffer } from 'buffer';
import { AbortError, checkFunction, checkInteger, codedError, invalidArgumentType, invalidArgumentValue, outOfRange } from 'internal/errors';
import { provided, required } from 'internal/optional';
import { StringDecoder } from 'string_decoder';
import {
  continue_writing,
  cork,
  default_high_water_mark,
  destroy,
  emitted_end,
  end,
  fail_stream as fail,
  get_need_drain,
  get_readable,
  get_readable_aborted,
  get_writable,
  get_writable_aborted,
  is_paused as isPaused,
  on,
  pause,
  push,
  read,
  read_more,
  readable_class,
  readable_state,
  resume,
  set_default_high_water_mark,
  set_encoding as setEncoding,
  set_up,
  transform_read,
  transform_write,
  uncork,
  unshift,
  update_listening as updateListening,
  writable_class,
  writable_state,
  write,
} from 'native:streams';

const nop = () => {};

const prematureClose = () =>
  codedError(Error, 'ERR_STREAM_PREMATURE_CLOSE', 'Premature close');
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

function defineGetter(target, name, get) {
  const set = Object.getOwnPropertyDescriptor(target, name)?.set;
  Object.defineProperty(target, name, { get, set, configurable: true, enumerable: false });
}

function inherit(constructor, parent) {
  Object.setPrototypeOf(constructor.prototype, parent.prototype);
  Object.setPrototypeOf(constructor, parent);
}

export const getDefaultHighWaterMark = (objectMode) => default_high_water_mark(objectMode);

export function setDefaultHighWaterMark(objectMode, value) {
  checkInteger(value, 'value', 0);
  set_default_high_water_mark(objectMode, value);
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

// What streams do for each chunk, and how they end, is in Rust (`streams.rs`).

const failures = {
  __proto__: null,
  alreadyFinished: () =>
    codedError(Error, 'ERR_STREAM_ALREADY_FINISHED', 'Cannot call end after a stream was finished'),
  calledTwice: () => codedError(Error, 'ERR_MULTIPLE_CALLBACK', 'Callback called multiple times'),
  destroyed: (name) =>
    codedError(Error, 'ERR_STREAM_DESTROYED', `Cannot call ${name} after a stream was destroyed`),
  nullChunk: () => codedError(TypeError, 'ERR_STREAM_NULL_VALUES', 'May not write null values to stream'),
  pushAfterEnd: () => codedError(Error, 'ERR_STREAM_PUSH_AFTER_EOF', 'stream.push() after EOF'),
  unknownEncoding: (name) => codedError(TypeError, 'ERR_UNKNOWN_ENCODING', `Unknown encoding: ${name}`),
  unshiftAfterEnd: () =>
    codedError(Error, 'ERR_STREAM_UNSHIFT_AFTER_END_EVENT', 'stream.unshift() after end event'),
  writeAfterEnd: () => codedError(Error, 'ERR_STREAM_WRITE_AFTER_END', 'write after end'),
  wrongChunk: (chunk) =>
    invalidArgumentType(
      'chunk',
      'of type string or an instance of Buffer, TypedArray, or DataView',
      chunk,
    ),
  wrongMark: (name, value) =>
    codedError(
      TypeError,
      'ERR_INVALID_ARG_VALUE',
      `The property '${name}' is invalid. Received ${value}`,
    ),
};

function toBuffer(chunk) {
  if (chunk instanceof Buffer) return chunk;
  if (!(chunk instanceof Uint8Array)) return undefined;
  return Buffer.from(chunk.buffer, chunk.byteOffset, chunk.byteLength);
}

/** What happens when a stream of another library has an error, as one that something is piped to. */
function failOther(stream, error, isSync) {
  const { _readableState: r, _writableState: w } = stream;
  if (r?.destroyed || w?.destroyed) return;
  if (r?.autoDestroy || w?.autoDestroy) {
    stream.destroy(error);
    return;
  }
  if (w && !w.errored) w.errored = error;
  if (r && !r.errored) r.errored = error;
  const emit = () => {
    if (r?.errorEmitted || w?.errorEmitted) return;
    if (r) r.errorEmitted = true;
    if (w) w.errorEmitted = true;
    stream.emit('error', error);
  };
  if (isSync) process.nextTick(emit);
  else emit();
}

set_up({
  failures,
  listenerCount: EventEmitter.prototype.listenerCount,
  parent: Stream.prototype,
  StringDecoder,
  toBuffer,
  fail: failOther,
});

/** Runs `_construct`, if the stream has one, before anything else. */
function construct(stream, callback) {
  const { _readableState: r, _writableState: w } = stream;
  const isFirst = stream.listenerCount('constructed') === 0;
  if (r) r.constructed = false;
  if (w) w.constructed = false;
  stream.once('constructed', callback);
  if (!isFirst) return;
  let isCalled = false;
  const onConstruct = (error) => {
    if (isCalled) {
      fail(stream, error ?? failures.calledTwice());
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

const ReadableState = readable_class();

export function Readable(options) {
  if (!(this instanceof Readable)) return new Readable(options);
  const isDuplex = this instanceof Duplex;
  this._readableState = readable_state(options, isDuplex);
  if (options) {
    if (typeof options.read === 'function') this._read = options.read;
    if (typeof options.destroy === 'function') this._destroy = options.destroy;
    if (typeof options.construct === 'function') this._construct = options.construct;
    if (options.signal && !isDuplex) addAbortSignal(options.signal, this);
  }
  Stream.call(this, options);
  if (typeof this._construct === 'function') construct(this, () => read_more(this));
}
inherit(Readable, Stream);

defineAll(Readable.prototype, {
  destroy,
  _undestroy() {
    this._readableState = readable_state({}, false);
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
  push,
  unshift,
  isPaused,
  setEncoding,
  read,
  pipe(target, options) {
    const source = this;
    const state = this._readableState;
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
      (state.awaitDrainWriters ??= new Set()).add(target);
      source.pause();
      if (onDrain) return;
      onDrain = () => {
        const { awaitDrainWriters: full } = state;
        full?.delete(target);
        if (!full?.size && source.listenerCount('data') > 0) source.resume();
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
      if (onDrain && state.awaitDrainWriters?.has(target)) onDrain();
    };
    target.on('unpipe', onUnpipe);
    target.emit('pipe', source);
    if (target.writableNeedDrain === true) waitForDrain();
    else if (!state.flowing) source.resume();
    return target;
  },
  unpipe(target) {
    const state = this._readableState;
    const removed =
      target === undefined ? state.pipes : state.pipes.filter((own) => own === target).slice(0, 1);
    if (removed.length === 0) return this;
    if (target === undefined) state.pipes = [];
    else state.pipes.splice(state.pipes.indexOf(target), 1);
    if (state.pipes.length === 0) this.pause();
    for (const own of removed) own.emit('unpipe', this, { hasUnpiped: false });
    return this;
  },
  on,
  removeListener(event, listener) {
    Stream.prototype.removeListener.call(this, event, listener);
    if (event === 'readable') updateListening(this);
    return this;
  },
  removeAllListeners(...args) {
    Stream.prototype.removeAllListeners.apply(this, args);
    if (args.length === 0 || args[0] === 'readable') updateListening(this);
    return this;
  },
  resume,
  pause,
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
  set readable(value) {
    if (this._readableState) this._readableState.readable = Boolean(value);
  },
  get readableDidRead() {
    return this._readableState.dataEmitted;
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
});
defineGetter(Readable.prototype, 'readable', get_readable);
defineGetter(Readable.prototype, 'readableAborted', get_readable_aborted);
defineGetter(Readable.prototype, 'readableEnded', emitted_end);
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
          throw failures.nullChunk();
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

const WritableState = writable_class();

export function Writable(options) {
  const isDuplex = this instanceof Duplex;
  if (!isDuplex && !Function.prototype[Symbol.hasInstance].call(Writable, this)) {
    return new Writable(options);
  }
  this._writableState = writable_state(options, isDuplex);
  if (options) {
    if (typeof options.write === 'function') this._write = options.write;
    if (typeof options.writev === 'function') this._writev = options.writev;
    if (typeof options.destroy === 'function') this._destroy = options.destroy;
    if (typeof options.final === 'function') this._final = options.final;
    if (typeof options.construct === 'function') this._construct = options.construct;
    if (options.signal) addAbortSignal(options.signal, this);
  }
  Stream.call(this, options);
  if (typeof this._construct === 'function') construct(this, () => continue_writing(this));
}
inherit(Writable, Stream);
Object.defineProperty(Writable, Symbol.hasInstance, {
  value: function (value) {
    if (Function.prototype[Symbol.hasInstance].call(this, value)) return true;
    return this === Writable && value?._writableState instanceof WritableState;
  },
});

const writableMembers = {
  write,
  end,
  cork,
  uncork,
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
  get writableHighWaterMark() {
    return this._writableState?.highWaterMark;
  },
  get writableCorked() {
    return this._writableState ? this._writableState.corked : 0;
  },
  get writableLength() {
    return this._writableState?.length;
  },
};

function defineWritable(target) {
  defineAll(target, writableMembers);
  defineGetter(target, 'writable', get_writable);
  defineGetter(target, 'writableNeedDrain', get_need_drain);
  defineGetter(target, 'writableAborted', get_writable_aborted);
}

defineWritable(Writable.prototype);
defineAll(Writable.prototype, {
  _writev: null,
  destroy,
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
  this._readableState = readable_state(options, true);
  this._writableState = writable_state(options, true);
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
  if (typeof this._construct === 'function') {
    construct(this, () => {
      read_more(this);
      continue_writing(this);
    });
  }
}
inherit(Duplex, Readable);
defineWritable(Duplex.prototype);
defineAll(Duplex.prototype, {
  _writev: null,
  destroy,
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

export function Transform(options) {
  if (!(this instanceof Transform)) return new Transform(options);
  const mark = options?.readableHighWaterMark ?? options?.highWaterMark;
  Duplex.call(this, mark === 0 ? { ...options, writableHighWaterMark: options.writableHighWaterMark || 0 } : options);
  // It reads only once it has written.
  this._readableState.sync = false;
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
  _write: transform_write,
  _read: transform_read,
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
