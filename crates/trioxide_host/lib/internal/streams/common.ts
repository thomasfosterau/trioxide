// What the streams of the web platform share. The names are those of the Streams Standard
// (https://streams.spec.whatwg.org), whose abstract operations these modules follow; the messages
// of errors are Node's.
//
// Each public object has a record of its internal slots in a private field. Operations work on
// these records, whose `object` is the public one.

import { checkFunction, codedError, invalidArgumentType } from 'internal/errors';
import { required } from 'internal/optional';
import { define_global } from 'native:global';
import { inspect as show, set_clone_steps } from 'native:util';

export const custom = Symbol.for('nodejs.util.inspect.custom');

/** What constructors are called with to make an object of a record. */
export const INTERNAL = Symbol('internal');

export function invalidState(message, Base = TypeError) {
  return codedError(Base, 'ERR_INVALID_STATE', `Invalid state: ${message}`);
}

export function invalidThis(name) {
  return codedError(TypeError, 'ERR_INVALID_THIS', `Value of "this" must be of type ${name}`);
}

export function illegalConstructor() {
  return codedError(TypeError, 'ERR_ILLEGAL_CONSTRUCTOR', 'Illegal constructor');
}

/** The argument of a constructor that has to be an object, or nothing. */
export function optionalObject(value, name) {
  if (value === undefined) return {};
  if (value === null || (typeof value !== 'object' && typeof value !== 'function')) {
    throw invalidArgumentType(name, 'of type object', value);
  }
  return value;
}

/** Options, which `null` also stands for the lack of. */
export function optionsObject(value) {
  return value === null ? {} : optionalObject(value, 'options');
}

export function setHandled(promise) {
  promise.then(undefined, () => {});
}

async function invoke(callback, receiver, args) {
  return Reflect.apply(callback, receiver, args);
}

/** A method of an underlying source, sink or transformer, which always returns a promise. */
export function promiseCallback(object, key, name, count) {
  const callback = object[key];
  if (!callback) return async () => {};
  checkFunction(callback, `${name}.${key}`);
  return (...args) => invoke(callback, object, args.slice(0, count));
}

export function startCallback(object, name) {
  const callback = object.start;
  if (!callback) return () => {};
  checkFunction(callback, `${name}.start`);
  return (controller) => Reflect.apply(callback, object, [controller]);
}

export function extractHighWaterMark(strategy, otherwise) {
  const { highWaterMark } = strategy;
  if (highWaterMark === undefined) return otherwise;
  const value = +highWaterMark;
  if (Number.isNaN(value) || value < 0) {
    throw invalidValue(RangeError, 'property', 'strategy.highWaterMark', value);
  }
  return value;
}

export function extractSize(strategy) {
  const { size } = strategy;
  if (size === undefined) return () => 1;
  checkFunction(size, 'strategy.size');
  return (chunk) => Reflect.apply(size, undefined, [chunk]);
}

export function invalidValue(Base, kind, name, value, reason = 'is invalid') {
  const shown = show(value, {});
  return codedError(Base, 'ERR_INVALID_ARG_VALUE', `The ${kind} '${name}' ${reason}. Received ${shown}`);
}

/** The queue with sizes of a controller. */
export class Queue {
  #values = [];
  #sizes = [];
  #first = 0;
  total = 0;

  get length() {
    return this.#values.length - this.#first;
  }

  push(value, size) {
    this.#values.push(value);
    this.#sizes.push(size);
    this.total += size;
  }

  peek() {
    return this.#values[this.#first];
  }

  /** Puts something else in place of the first value. */
  replace(value, size) {
    this.total += size - this.#sizes[this.#first];
    this.#values[this.#first] = value;
    this.#sizes[this.#first] = size;
  }

  shift() {
    const at = this.#first++;
    const value = this.#values[at];
    this.#values[at] = undefined;
    this.total = Math.max(0, this.total - this.#sizes[at]);
    if (this.#first > 32 && this.#first * 2 > this.#values.length) {
      this.#values = this.#values.slice(this.#first);
      this.#sizes = this.#sizes.slice(this.#first);
      this.#first = 0;
    }
    return value;
  }

  clear() {
    this.#values = [];
    this.#sizes = [];
    this.#first = 0;
    this.total = 0;
  }
}

/** What a `ReadableStream` keeps for itself. */
export class ReadableRecord {
  object = undefined;
  controller = undefined;
  isDisturbed = false;
  reader = undefined;
  state = 'readable';
  storedError = undefined;
  closing = undefined;
}

/** What a reader of either kind keeps for itself. */
export class ReaderRecord {
  outcome = 'open';
  reason = undefined;
  closing = undefined;

  constructor(object, stream, isBYOB) {
    this.object = object;
    this.stream = stream;
    this.requests = [];
    this.isBYOB = Boolean(isBYOB);
  }

  /** The promise that settles once the stream closes or fails. Few ask for it. */
  get closed() {
    if (this.closing === undefined) {
      this.closing = Promise.withResolvers();
      if (this.outcome === 'closed') this.closing.resolve();
      else if (this.outcome === 'failed') this.fail(this.reason);
    }
    return this.closing.promise;
  }

  close() {
    this.outcome = 'closed';
    this.closing?.resolve();
  }

  fail(error) {
    this.outcome = 'failed';
    this.reason = error;
    if (this.closing === undefined) return;
    setHandled(this.closing.promise);
    this.closing.reject(error);
  }

  /** Fails, whatever happened before. */
  release(error) {
    if (this.outcome !== 'open') this.closing = undefined;
    this.fail(error);
  }
}

/** A read that settles a promise. */
export class ReadRequest {
  constructor(resolve, reject) {
    this.resolve = resolve;
    this.reject = reject;
  }

  chunk(value) {
    this.resolve({ value, done: false });
  }

  close(value) {
    this.resolve({ value, done: true });
  }

  error(error) {
    this.reject(error);
  }
}

/** What the controllers of streams of values and of bytes have in common. */
export class ControllerRecord {
  object = undefined;
  queue = new Queue();
  isStarted = false;
  isPulling = false;
  pullsAgain = false;
  isClosing = false;
  /** What says how large a chunk is. */
  size = undefined;

  constructor(stream, algorithms, highWaterMark, isByteStream) {
    this.stream = stream;
    this.algorithms = algorithms;
    this.highWaterMark = Number(highWaterMark);
    this.isByteStream = Boolean(isByteStream);
  }

  /** Gives the first chunk to `request`, or lets it wait. */
  pull(request) {
    throw invalidState(`Unable to pull ${request}`);
  }

  /** Forgets the buffers to fill. */
  reset() {}

  /** Keeps no buffer for a reader that is gone. */
  release() {}
}

/** `EnqueueValueWithSize`. */
export function enqueueWithSize(queue: Queue, value, size) {
  const own = +size;
  if (Number.isNaN(own) || own < 0 || own === Infinity) {
    throw invalidValue(RangeError, 'argument', 'size', own);
  }
  queue.push(value, own);
}

/** Shows an object with a few properties, as Node does with streams. */
export function showAs(name, properties, depth, options, inspect) {
  // Deep in other objects Node shows `undefined`.
  if (depth < 0) return undefined;
  return `${name} ${inspect(properties, { ...options, depth: options.depth == null ? null : options.depth - 1 })}`;
}

/** Makes the members of an interface enumerable, and names it. */
export function defineInterface(Class, members) {
  for (const name of members) Object.defineProperty(Class.prototype, name, { enumerable: true });
  Object.defineProperty(Class.prototype, Symbol.toStringTag, { value: Class.name, configurable: true });
}

/**
 * Says how `structuredClone` treats the objects of a class: `clone` copies one. With an empty object
 * they can only be transferred, by those that say how, and with `null` they can't be cloned at all.
 */
export function defineClone(Class, steps) {
  set_clone_steps(Class.prototype, steps);
}

/** Lets the objects of a class of streams be transferred, if `internal/streams/transfer` is there. */
export function defineTransfer(Class) {
  const { name } = Class;
  const steps = () => required('streams/transfer', 'streams that can be transferred')[name];
  defineClone(Class, {
    name,
    transfer: (object) => steps().transfer(object),
    move: (object, copy) => steps().move(object, copy),
    send: (object) => steps().send(object),
    receive: (data) => steps().receive(data),
  });
}

/** Defines globals, as the import of a module does. */
export function defineGlobals(classes) {
  for (const [name, value] of Object.entries(classes)) {
    define_global(name, value);
  }
}
