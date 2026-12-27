// node:stream

import { EventEmitter } from 'events';
import { Buffer } from 'buffer';
import { AbortError, checkInteger, codedError, invalidArgumentType, invalidArgumentValue, outOfRange } from 'internal/errors';
import { provided, required } from 'internal/optional';
import { StringDecoder } from 'string_decoder';
import {
  add_abort_signal,
  async_iterator,
  continue_writing,
  cork,
  default_high_water_mark,
  destroy,
  destroy_any,
  drop_chunks as drop,
  emitted_end,
  end,
  every,
  fail_stream as fail,
  filter,
  find,
  finished_promise,
  flat_map as flatMap,
  for_each as forEach,
  get_need_drain,
  get_readable,
  get_readable_aborted,
  get_writable,
  get_writable_aborted,
  is_destroyed,
  is_paused as isPaused,
  is_writable,
  iterator,
  map,
  on,
  pause,
  pipe,
  pipeline as run_pipeline,
  pipeline_promise,
  push,
  read,
  read_more,
  readable_class,
  readable_from,
  readable_state,
  reduce,
  resume,
  set_default_high_water_mark,
  set_encoding as setEncoding,
  set_up,
  some,
  take,
  to_array as toArray,
  transform_read,
  transform_write,
  uncork,
  unpipe,
  unshift,
  update_listening as updateListening,
  when_finished,
  writable_class,
  writable_state,
  write,
} from 'native:streams';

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

export const addAbortSignal = add_abort_signal;
export const finished = when_finished;
export const isDestroyed = is_destroyed;
export const isWritable = is_writable;
export const pipeline = run_pipeline;
const destroyAny = destroy_any;
export { destroyAny as destroy };

const failures = {
  __proto__: null,
  aborted: (signal) => new AbortError(undefined, signal && { cause: signal.reason }),
  alreadyFinished: () =>
    codedError(Error, 'ERR_STREAM_ALREADY_FINISHED', 'Cannot call end after a stream was finished'),
  calledTwice: () => codedError(Error, 'ERR_MULTIPLE_CALLBACK', 'Callback called multiple times'),
  destroyed: (name) =>
    codedError(Error, 'ERR_STREAM_DESTROYED', `Cannot call ${name} after a stream was destroyed`),
  notAStream: (value) =>
    invalidArgumentType('stream', 'an instance of ReadableStream, WritableStream, or Stream', value),
  missingStreams: () =>
    codedError(TypeError, 'ERR_MISSING_ARGS', 'The "streams" argument must be specified'),
  nothingToReduce: () =>
    codedError(TypeError, 'ERR_MISSING_ARGS', 'Reduce of an empty stream requires an initial value'),
  notIterable: (value) => invalidArgumentType('iterable', 'an instance of Iterable', value),
  nullChunk: () => codedError(TypeError, 'ERR_STREAM_NULL_VALUES', 'May not write null values to stream'),
  prematureClose: () => codedError(Error, 'ERR_STREAM_PREMATURE_CLOSE', 'Premature close'),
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
  wrongConcurrency: (value) =>
    outOfRange('options.concurrency', '>= 1 && <= 9007199254740991', value),
  wrongCount: (value) => outOfRange('number', '>= 0', value),
  wrongFunction: (name, value) => invalidArgumentType(name, 'of type function', value),
  wrongOptions: (value) => invalidArgumentType('options', 'of type object', value),
  wrongPart: (value) =>
    invalidArgumentType(
      'body',
      'of type function or an instance of Blob, ReadableStream, WritableStream, Stream, Iterable, ' +
        'AsyncIterable, or Promise or { readable, writable } pair',
      value,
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
  web: () => provided('streams/web'),
  controller: () => (typeof AbortController === 'function' ? new AbortController() : undefined),
  isStandard: (stream) => stream === process.stdout || stream === process.stderr,
  Set,
  Buffer,
  Readable,
  PassThrough,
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
  pipe,
  unpipe,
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
  iterator,
  [Symbol.asyncIterator]: async_iterator,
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

Readable.from = readable_from;
Readable.ReadableState = ReadableState;

// The operators of readable streams

defineAll(Readable.prototype, {
  map,
  filter,
  flatMap,
  drop,
  take,
  forEach,
  toArray,
  some,
  every,
  find,
  reduce,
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
    if (options != null && typeof options !== 'object') throw failures.wrongOptions(options);
    if (isStream(stream) && !stream.writable) throw invalidArgumentValue('stream', stream, 'must be writable');
    const composed = compose(this, stream);
    if (options?.signal) addAbortSignal(options.signal, composed);
    return composed;
  },
});

export const promises = { finished: finished_promise, pipeline: pipeline_promise };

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
