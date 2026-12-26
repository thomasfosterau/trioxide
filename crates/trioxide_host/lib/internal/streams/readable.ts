// ReadableStream and what belongs to it (Streams Standard §4).

import { codedError, invalidArgumentType } from 'internal/errors';
import { inspect as show } from 'native:util';
import {
  ControllerRecord, INTERNAL, ReadRequest, ReadableRecord, ReaderRecord, custom, defineInterface, defineTransfer, enqueueWithSize, extractHighWaterMark, extractSize,
  illegalConstructor, invalidState, invalidThis, invalidValue, optionalObject, optionsObject,
  promiseCallback, setHandled, showAs, startCallback,
} from 'internal/streams/common';
import * as bytes from 'internal/streams/bytes';
import {
  WritableStream, abortStream, acquireWriter, closeWriter, isClosing, isLocked as isWritableLocked,
  releaseWriter, writableOf, writeTo,
} from 'internal/streams/writable';

const AsyncIteratorPrototype = Object.getPrototypeOf(Object.getPrototypeOf(async function* () {}).prototype);

let streamOf;

export class ReadableStream {
  #own;

  static {
    streamOf = (value) => (value !== null && typeof value === 'object' && #own in value ? value.#own : undefined);
  }

  constructor(source = undefined, strategy = undefined) {
    if (source === INTERNAL) {
      this.#own = strategy;
      strategy.object = this;
      return;
    }
    const underlying = optionalObject(source, 'source');
    const queuing = strategy === null ? {} : optionalObject(strategy, 'strategy');
    const own = new ReadableRecord();
    this.#own = own;
    own.object = this;
    const { type } = underlying;
    if (`${type}` === 'bytes') {
      if (queuing.size !== undefined) throw invalidValue(RangeError, 'property', 'strategy.size', queuing.size);
      const highWaterMark = extractHighWaterMark(queuing, 0);
      const { autoAllocateChunkSize } = underlying;
      if (autoAllocateChunkSize === 0) {
        throw invalidValue(TypeError, 'property', 'source.autoAllocateChunkSize', autoAllocateChunkSize);
      }
      bytes.setUp(own, algorithmsOf(underlying), highWaterMark, autoAllocateChunkSize);
      return;
    }
    if (type !== undefined) throw invalidValue(TypeError, 'property', 'source.type', type);
    const size = extractSize(queuing);
    setUpController(own, algorithmsOf(underlying), extractHighWaterMark(queuing, 1), size);
  }

  static from(iterable) {
    return fromIterable(iterable).object;
  }

  get locked() {
    return check(this).reader !== undefined;
  }

  cancel(reason = undefined) {
    const stream: ReadableRecord | undefined = streamOf(this);
    if (stream === undefined) return Promise.reject(invalidThis('ReadableStream'));
    if (stream.reader !== undefined) return Promise.reject(invalidState('ReadableStream is locked'));
    return cancelStream(stream, reason);
  }

  getReader(options = undefined) {
    const stream: ReadableRecord = check(this);
    const { mode } = optionsObject(options);
    if (mode === undefined) return acquireReader(stream).object;
    if (`${mode}` !== 'byob') throw invalidValue(TypeError, 'property', 'options.mode', mode);
    return new ReadableStreamBYOBReader(this);
  }

  pipeThrough(transform, options = undefined) {
    const stream: ReadableRecord = check(this);
    const readable = transform?.readable;
    if (streamOf(readable) === undefined) {
      throw invalidArgumentType('transform.readable', 'an instance of ReadableStream', readable);
    }
    const writable = writableOf(transform.writable);
    if (writable === undefined) {
      throw invalidArgumentType('transform.writable', 'an instance of WritableStream', transform.writable);
    }
    const { preventAbort, preventCancel, preventClose, signal } = optionsObject(options);
    checkSignal(signal);
    if (stream.reader !== undefined) throw invalidState('The ReadableStream is locked');
    if (isWritableLocked(writable)) throw invalidState('The WritableStream is locked');
    setHandled(pipe(stream, writable, !!preventClose, !!preventAbort, !!preventCancel, signal));
    return readable;
  }

  pipeTo(destination, options = undefined) {
    try {
      const stream: ReadableRecord = check(this);
      const writable = writableOf(destination);
      if (writable === undefined) {
        throw invalidArgumentType('transform.writable', 'an instance of WritableStream', destination);
      }
      const { preventAbort, preventCancel, preventClose, signal } = optionsObject(options);
      checkSignal(signal);
      if (stream.reader !== undefined) throw invalidState('The ReadableStream is locked');
      if (isWritableLocked(writable)) throw invalidState('The WritableStream is locked');
      return pipe(stream, writable, !!preventClose, !!preventAbort, !!preventCancel, signal);
    } catch (error) {
      return Promise.reject(error);
    }
  }

  tee() {
    return tee(check(this), false).map((branch) => branch.object);
  }

  values(options = undefined) {
    const stream: ReadableRecord = check(this);
    return iterate(stream, !!optionsObject(options).preventCancel);
  }

  [custom](depth, options, inspect) {
    const { controller, state } = check(this);
    return showAs('ReadableStream', {
      locked: this.locked,
      state,
      supportsBYOB: controller.isByteStream,
    }, depth, options, inspect);
  }
}
Object.defineProperty(ReadableStream.prototype, Symbol.asyncIterator, {
  value: ReadableStream.prototype.values,
  configurable: true,
  writable: true,
});
Object.defineProperty(ReadableStream, 'from', { enumerable: true });
defineInterface(ReadableStream, ['locked', 'cancel', 'getReader', 'pipeThrough', 'pipeTo', 'tee', 'values']);
defineTransfer(ReadableStream);

export { streamOf as readableOf };

function check(value) {
  const stream: ReadableRecord | undefined = streamOf(value);
  if (stream === undefined) throw invalidThis('ReadableStream');
  return stream;
}

function checkSignal(signal) {
  if (signal !== undefined && !(signal instanceof AbortSignal)) {
    throw invalidArgumentType('options.signal', 'an instance of AbortSignal', signal);
  }
}

function algorithmsOf(source) {
  const start = startCallback(source, 'source');
  const pull = promiseCallback(source, 'pull', 'source', 1);
  return { start, pull, cancel: promiseCallback(source, 'cancel', 'source', 1) };
}

const NOTHING = async () => {};

/** `CreateReadableStream`. */
export function createReadable(pull, cancel, highWaterMark = 1, size = () => 1, start = () => {}) {
  const stream = new ReadableRecord();
  new ReadableStream(INTERNAL, stream);
  setUpController(stream, { start, pull, cancel }, highWaterMark, size);
  return stream;
}

/** `CreateReadableByteStream`. */
export function createReadableBytes(pull, cancel = NOTHING, highWaterMark = 0) {
  const stream = new ReadableRecord();
  new ReadableStream(INTERNAL, stream);
  bytes.setUp(stream, { start: () => {}, pull, cancel }, highWaterMark, undefined);
  return stream;
}

function fromIterable(iterable) {
  const method = iterable[Symbol.asyncIterator] ?? iterable[Symbol.iterator];
  if (method === undefined) {
    const shown = show(iterable, {});
    throw codedError(TypeError, 'ERR_ARG_NOT_ITERABLE', `${shown} must be iterable`);
  }
  let iterator;
  if (iterable[Symbol.asyncIterator] != null) {
    iterator = Reflect.apply(method, iterable, []);
  } else {
    const inner = Reflect.apply(method, iterable, []);
    if (inner !== null && typeof inner === 'object') {
      iterator = (async function* () {
        return yield* { [Symbol.iterator]: () => inner };
      })();
    }
  }
  if (typeof iterator !== 'object' || iterator === null) {
    throw invalidState('The iterator method must return an object');
  }
  const { next } = iterator;
  const checkObject = (value, name) => {
    if (typeof value !== 'object' || value === null) {
      throw invalidState(`The promise returned by the iterator.${name}() method must fulfill with an object`);
    }
  };
  const stream = createReadable(
    async () => {
      const result = Reflect.apply(next, iterator, []);
      if (typeof result !== 'object' || result === null) {
        throw invalidState('The iterator.next() method must return an object');
      }
      return Promise.resolve(result).then((own) => {
        checkObject(own, 'next');
        if (own.done) closeController(stream.controller);
        else enqueue(stream.controller, own.value);
      });
    },
    async (reason) => {
      const finish = iterator.return;
      if (finish === undefined) return undefined;
      return Promise.resolve(Reflect.apply(finish, iterator, [reason])).then((own) => checkObject(own, 'return'));
    },
    0,
  );
  return stream;
}

function iterate(stream, preventCancel) {
  const reader = acquireReader(stream);
  let isDone = false;
  let isStarted = false;
  let current;

  function nextSteps() {
    if (isDone) return Promise.resolve({ done: true, value: undefined });
    if (reader.stream === undefined) {
      return Promise.reject(invalidState('The reader is not bound to a ReadableStream'));
    }
    const { promise, resolve, reject } = Promise.withResolvers();
    read(reader, {
      chunk(value) {
        current = undefined;
        resolve({ value, done: false });
      },
      close() {
        current = undefined;
        isDone = true;
        release(reader);
        resolve({ done: true, value: undefined });
      },
      error(error) {
        current = undefined;
        isDone = true;
        release(reader);
        reject(error);
      },
    });
    return promise;
  }

  async function returnSteps(value) {
    if (isDone) return { done: true, value };
    isDone = true;
    if (reader.stream === undefined) throw invalidState('The reader is not bound to a ReadableStream');
    if (preventCancel) {
      release(reader);
      return { done: true, value };
    }
    const result = cancelStream(reader.stream, value);
    release(reader);
    await result;
    return { done: true, value };
  }

  return {
    __proto__: AsyncIteratorPrototype,
    next() {
      // As in Node, the first read waits until the controller has started.
      if (!isStarted) current = Promise.resolve();
      isStarted = true;
      current = current === undefined ? nextSteps() : current.then(nextSteps, nextSteps);
      return current;
    },
    return(value) {
      isStarted = true;
      const steps = () => returnSteps(value);
      current = current === undefined ? steps() : current.then(steps, steps);
      return current;
    },
    [Symbol.asyncIterator]() {
      return this;
    },
  };
}

/** `ReadableStreamPipeTo`. */
export function pipe(source, destination, preventClose, preventAbort, preventCancel, signal) {
  const reader = acquireReader(source);
  const writer = acquireWriter(destination);
  source.isDisturbed = true;
  const { promise, resolve, reject } = Promise.withResolvers();
  let isShuttingDown = false;
  let currentWrite = Promise.resolve();

  function finalize(isFailed, error) {
    releaseWriter(writer);
    release(reader);
    signal?.removeEventListener('abort', abort);
    if (isFailed) reject(error);
    else resolve();
  }

  async function waitForWrites() {
    const write = currentWrite;
    await write;
    if (write !== currentWrite) await waitForWrites();
  }

  function shutDown(isFailed, error, action = undefined) {
    if (isShuttingDown) return;
    isShuttingDown = true;
    const complete = () => {
      if (action === undefined) finalize(isFailed, error);
      else action().then(() => finalize(isFailed, error), (own) => finalize(true, own));
    };
    if (destination.state === 'writable' && !isClosing(destination)) {
      waitForWrites().then(complete, (own) => finalize(true, own));
    } else {
      complete();
    }
  }

  function abort() {
    const { reason } = signal;
    const actions = [];
    if (!preventAbort) {
      actions.push(() => (destination.state === 'writable' ? abortStream(destination, reason) : Promise.resolve()));
    }
    if (!preventCancel) {
      actions.push(() => (source.state === 'readable' ? cancelStream(source, reason) : Promise.resolve()));
    }
    shutDown(true, reason, () => Promise.all(actions.map((action) => action())));
  }

  async function step() {
    if (isShuttingDown) return true;
    await writer.ready.promise;
    const next = Promise.withResolvers();
    read(reader, {
      chunk(value) {
        currentWrite = writeTo(writer, value);
        setHandled(currentWrite);
        next.resolve(false);
      },
      close: () => next.resolve(true),
      error: next.reject,
    });
    return next.promise;
  }

  async function run() {
    while (!(await step()));
  }

  if (signal !== undefined) {
    if (signal.aborted) {
      abort();
      return promise;
    }
    signal.addEventListener('abort', abort, { once: true });
  }
  setHandled(run());

  const watchError = (stream, closed, action) => {
    if (stream.state === 'errored') action(stream.storedError);
    else closed.then(undefined, action);
  };
  watchError(source, reader.closed, (error) => {
    shutDown(true, error, preventAbort ? undefined : () => abortStream(destination, error));
  });
  watchError(destination, writer.closed.promise, (error) => {
    shutDown(true, error, preventCancel ? undefined : () => cancelStream(source, error));
  });
  const onClose = () => shutDown(false, undefined, preventClose ? undefined : () => closeWriter(writer));
  if (source.state === 'closed') onClose();
  else reader.closed.then(onClose, () => {});

  if (isClosing(destination) || destination.state === 'closed') {
    const error = invalidState('Destination WritableStream is closed');
    shutDown(true, error, preventCancel ? undefined : () => cancelStream(source, error));
  }
  return promise;
}

/** `ReadableStreamTee`. A stream of bytes is read with a default reader, whatever its branches
 * are read with. */
export function tee(stream, clonesForSecond) {
  const { isByteStream } = stream.controller;
  const reader = acquireReader(stream);
  const branches = [];
  const isCanceled = [false, false];
  const reasons = [undefined, undefined];
  const canceled = Promise.withResolvers();
  let isReading = false;
  let readsAgain = false;

  const each = (action) => {
    for (const index of [0, 1]) if (!isCanceled[index]) action(branches[index].controller, index);
  };

  async function pull() {
    if (isReading) {
      readsAgain = isByteStream;
      return;
    }
    isReading = true;
    read(reader, {
      chunk(value) {
        queueMicrotask(() => {
          readsAgain = false;
          let second = value;
          if (!isByteStream) isReading = false;
          if (!isCanceled[1] && (clonesForSecond || (isByteStream && !isCanceled[0]))) {
            try {
              second = isByteStream ? value.slice() : structuredClone(value);
            } catch (error) {
              each((controller) => controllerError(controller, error));
              canceled.resolve(cancelStream(stream, error));
              return;
            }
          }
          each((controller, index) => enqueue(controller, index === 0 ? value : second));
          isReading = false;
          if (readsAgain) pull();
        });
      },
      close() {
        const finish = () => {
          isReading = false;
          each(closeController);
          if (isByteStream) for (const { controller } of branches) bytes.respondToClose(controller);
          if (!isCanceled[0] || !isCanceled[1]) canceled.resolve();
        };
        // Node waits here with streams of values.
        if (isByteStream) finish();
        else process.nextTick(finish);
      },
      error() {
        isReading = false;
      },
    });
  }

  for (const index of [0, 1]) {
    const cancel = (reason) => {
      isCanceled[index] = true;
      reasons[index] = reason;
      if (isCanceled[1 - index]) canceled.resolve(cancelStream(stream, reasons));
      return canceled.promise;
    };
    branches.push(isByteStream ? createReadableBytes(pull, cancel) : createReadable(pull, cancel));
  }
  reader.closed.then(undefined, (error) => {
    for (const { controller } of branches) controllerError(controller, error);
    if (!isCanceled[0] || !isCanceled[1]) canceled.resolve();
  });
  return branches;
}

/** `ReadableStreamCancel`. */
export function cancelStream(stream: ReadableRecord, reason) {
  stream.isDisturbed = true;
  if (stream.state === 'closed') return Promise.resolve();
  if (stream.state === 'errored') return Promise.reject(stream.storedError);
  closeStream(stream);
  const controller: ControllerRecord = stream.controller;
  const reader: ReaderRecord | undefined = stream.reader;
  if (reader?.isBYOB) for (const request of reader.requests.splice(0)) request.close(undefined);
  controller.queue.clear();
  controller.reset();
  const canceled = controller.algorithms.cancel(reason);
  controller.algorithms = undefined;
  return canceled.then(() => {});
}

/** `ReadableStreamClose`. */
export function closeStream(stream: ReadableRecord) {
  stream.state = 'closed';
  stream.closing?.resolve();
  const reader: ReaderRecord | undefined = stream.reader;
  if (reader === undefined) return;
  reader.close();
  if (!reader.isBYOB) for (const request of reader.requests.splice(0)) request.close();
}

/** `ReadableStreamError`. */
export function errorStream(stream: ReadableRecord, error) {
  stream.state = 'errored';
  stream.storedError = error;
  stream.closing?.reject(error);
  const reader: ReaderRecord | undefined = stream.reader;
  if (reader === undefined) return;
  reader.fail(error);
  for (const request of reader.requests.splice(0)) request.error(error);
}

/** A promise that settles once a stream is closed or fails, whoever reads it. */
export function whenClosed(object) {
  const stream: ReadableRecord | undefined = streamOf(object);
  if (stream.state === 'closed') return Promise.resolve();
  if (stream.state === 'errored') return Promise.reject(stream.storedError);
  stream.closing ??= Promise.withResolvers();
  return stream.closing.promise;
}

// Readers.

let readerOf;
let byobReaderOf;

function initialize(object, stream: ReadableRecord, isBYOB) {
  const reader: ReaderRecord = new ReaderRecord(object, stream, isBYOB);
  stream.reader = reader;
  if (stream.state === 'closed') reader.close();
  if (stream.state === 'errored') reader.fail(stream.storedError);
  return reader;
}

/** Releases a reader's lock. Its reads that still wait fail. */
export function release(reader: ReaderRecord) {
  const stream: ReadableRecord = reader.stream;
  const error = invalidState('Reader released');
  reader.release(error);
  stream.controller.release();
  stream.reader = undefined;
  reader.stream = undefined;
  if (reader.requests.length > 0) {
    const releasing = invalidState('Releasing reader');
    for (const request of reader.requests.splice(0)) request.error(releasing);
  }
}

/** `ReadableStreamDefaultReaderRead`. */
export function read(reader: ReaderRecord, request) {
  const stream: ReadableRecord = reader.stream;
  stream.isDisturbed = true;
  if (stream.state === 'closed') request.close();
  else if (stream.state === 'errored') request.error(stream.storedError);
  else stream.controller.pull(request);
}

function cancelReader(reader: ReaderRecord | undefined, name, reason) {
  if (reader === undefined) return Promise.reject(invalidThis(name));
  if (reader.stream === undefined) return Promise.reject(invalidState('The reader is not attached to a stream'));
  return cancelStream(reader.stream, reason);
}

function resolvers() {
  const { promise, resolve, reject } = Promise.withResolvers();
  return { promise, request: new ReadRequest(resolve, reject) };
}

function showReader(name, reader, depth, options, inspect) {
  return showAs(name, {
    stream: reader.stream?.object,
    [reader.isBYOB ? 'readIntoRequests' : 'readRequests']: reader.requests.length,
    close: reader.closed,
  }, depth, options, inspect);
}

export class ReadableStreamDefaultReader {
  #own;

  static {
    readerOf = (value) => (value !== null && typeof value === 'object' && #own in value ? value.#own : undefined);
  }

  constructor(stream) {
    const own: ReadableRecord | undefined = streamOf(stream);
    if (own === undefined) throw invalidArgumentType('stream', 'an instance of ReadableStream', stream);
    if (own.reader !== undefined) throw invalidState('ReadableStream is locked');
    this.#own = initialize(this, own, false);
  }

  read() {
    const reader: ReaderRecord | undefined = readerOf(this);
    if (reader === undefined) return Promise.reject(invalidThis('ReadableStreamDefaultReader'));
    if (reader.stream === undefined) return Promise.reject(invalidState('The reader is not attached to a stream'));
    const { promise, request } = resolvers();
    read(reader, request);
    return promise;
  }

  releaseLock() {
    const reader: ReaderRecord | undefined = readerOf(this);
    if (reader === undefined) throw invalidThis('ReadableStreamDefaultReader');
    if (reader.stream !== undefined) release(reader);
  }

  get closed() {
    const reader: ReaderRecord | undefined = readerOf(this);
    if (reader === undefined) return Promise.reject(invalidThis('ReadableStreamDefaultReader'));
    return reader.closed;
  }

  cancel(reason = undefined) {
    return cancelReader(readerOf(this), 'ReadableStreamDefaultReader', reason);
  }

  [custom](depth, options, inspect) {
    return showReader('ReadableStreamDefaultReader', readerOf(this), depth, options, inspect);
  }
}
defineInterface(ReadableStreamDefaultReader, ['closed', 'read', 'releaseLock', 'cancel']);

export function acquireReader(stream) {
  return readerOf(new ReadableStreamDefaultReader(stream.object));
}

export class ReadableStreamBYOBReader {
  #own;

  static {
    byobReaderOf = (value) => (value !== null && typeof value === 'object' && #own in value ? value.#own : undefined);
  }

  constructor(stream) {
    const own: ReadableRecord | undefined = streamOf(stream);
    if (own === undefined) throw invalidArgumentType('stream', 'an instance of ReadableStream', stream);
    if (own.reader !== undefined) throw invalidState('ReadableStream is locked');
    if (!own.controller.isByteStream) {
      throw invalidValue(TypeError, 'argument', 'stream', stream, 'must be a byte stream');
    }
    this.#own = initialize(this, own, true);
  }

  async read(view, options = undefined) {
    const reader: ReaderRecord | undefined = byobReaderOf(this);
    if (reader === undefined) throw invalidThis('ReadableStreamBYOBReader');
    if (!ArrayBuffer.isView(view)) {
      throw invalidArgumentType('view', 'an instance of Buffer, TypedArray, or DataView', view);
    }
    const { min = 1 } = optionsObject(options);
    if (view.byteLength === 0 || view.buffer.byteLength === 0) {
      throw invalidState('View or Viewed ArrayBuffer is zero-length or detached');
    }
    if (typeof min !== 'number') throw invalidArgumentType('options.min', 'of type number', min);
    if (!Number.isInteger(min)) throw invalidValue(TypeError, 'property', 'options.min', min, 'must be an integer');
    if (min <= 0) throw invalidValue(TypeError, 'property', 'options.min', min, 'must be greater than 0');
    const isWords = !(view instanceof DataView);
    const most = isWords ? view.length : view.byteLength;
    if (min > most) {
      throw codedError(
        RangeError,
        'ERR_OUT_OF_RANGE',
        `The value of "options.min" is out of range. It must be <= view.${isWords ? 'length' : 'byteLength'}. Received ${min}`,
      );
    }
    if (reader.stream === undefined) throw invalidState('The reader is not attached to a stream');
    const { promise, request } = resolvers();
    const { stream } = reader;
    stream.isDisturbed = true;
    if (stream.state === 'errored') request.error(stream.storedError);
    else bytes.pullInto(stream.controller, view, min, request);
    return promise;
  }

  releaseLock() {
    const reader: ReaderRecord | undefined = byobReaderOf(this);
    if (reader === undefined) throw invalidThis('ReadableStreamBYOBReader');
    if (reader.stream !== undefined) release(reader);
  }

  get closed() {
    const reader: ReaderRecord | undefined = byobReaderOf(this);
    if (reader === undefined) return Promise.reject(invalidThis('ReadableStreamBYOBReader'));
    return reader.closed;
  }

  cancel(reason = undefined) {
    return cancelReader(byobReaderOf(this), 'ReadableStreamBYOBReader', reason);
  }

  [custom](depth, options, inspect) {
    return showReader('ReadableStreamBYOBReader', byobReaderOf(this), depth, options, inspect);
  }
}
defineInterface(ReadableStreamBYOBReader, ['closed', 'read', 'releaseLock', 'cancel']);

// The controller of a stream of values. Its record and that of a stream of bytes have in common
// `isByteStream`, `queue`, `algorithms` and `pull`.

let controllerOf;

export class ReadableStreamDefaultController {
  #own;

  static {
    controllerOf = (value) => {
      if (value === null || typeof value !== 'object' || !(#own in value)) {
        throw invalidThis('ReadableStreamDefaultController');
      }
      return value.#own;
    };
  }

  constructor(key = undefined, own = undefined) {
    if (key !== INTERNAL) throw illegalConstructor();
    this.#own = own;
  }

  get desiredSize() {
    return desiredSize(controllerOf(this));
  }

  close() {
    const controller: ValueController = controllerOf(this);
    if (!canCloseOrEnqueue(controller)) throw invalidState('Controller is already closed');
    closeController(controller);
  }

  enqueue(chunk = undefined) {
    const controller: ValueController = controllerOf(this);
    if (!canCloseOrEnqueue(controller)) throw invalidState('Controller is already closed');
    enqueue(controller, chunk);
  }

  error(error = undefined) {
    controllerError(controllerOf(this), error);
  }

  [custom](depth, options, inspect) {
    controllerOf(this);
    return showAs('ReadableStreamDefaultController', {}, depth, options, inspect);
  }
}
defineInterface(ReadableStreamDefaultController, ['desiredSize', 'close', 'enqueue', 'error']);

class ValueController extends ControllerRecord {
  constructor(stream, algorithms, highWaterMark, size) {
    super(stream, algorithms, highWaterMark, false);
    this.size = size;
  }

  pull(request) {
    if (this.queue.length === 0) {
      const reader: ReaderRecord = this.stream.reader;
      reader.requests.push(request);
      pullIfNeeded(this);
      return;
    }
    const chunk = this.queue.shift();
    if (this.isClosing && this.queue.length === 0) {
      this.algorithms = undefined;
      closeStream(this.stream);
    } else {
      pullIfNeeded(this);
    }
    request.chunk(chunk);
  }
}

function setUpController(stream: ReadableRecord, algorithms, highWaterMark, size) {
  const controller = new ValueController(stream, algorithms, highWaterMark, size);
  controller.object = new ReadableStreamDefaultController(INTERNAL, controller);
  stream.controller = controller;
  start(controller, pullIfNeeded);
}

/** Starts either kind of controller. */
export function start(controller: ControllerRecord, pullIfNeeded) {
  const result = controller.algorithms.start(controller.object);
  new Promise((resolve) => resolve(result)).then(
    () => {
      controller.isStarted = true;
      pullIfNeeded(controller);
    },
    (error) => controllerError(controller, error),
  );
}

/** Asks the source of either kind of controller for more. */
export function pullFrom(controller: ControllerRecord, pullIfNeeded) {
  if (controller.isPulling) {
    controller.pullsAgain = true;
    return;
  }
  controller.isPulling = true;
  controller.algorithms.pull(controller.object).then(
    () => {
      controller.isPulling = false;
      if (controller.pullsAgain) {
        controller.pullsAgain = false;
        pullIfNeeded(controller);
      }
    },
    (error) => controllerError(controller, error),
  );
}

function pullIfNeeded(controller: ControllerRecord) {
  if (shouldPull(controller)) pullFrom(controller, pullIfNeeded);
}

function shouldPull(controller: ControllerRecord) {
  if (!canCloseOrEnqueue(controller) || !controller.isStarted) return false;
  const stream: ReadableRecord = controller.stream;
  const reader: ReaderRecord | undefined = stream.reader;
  return reader?.requests.length > 0 || desiredSize(controller) > 0;
}

/** Whether the stream has no room for more. */
export function hasBackpressure(controller: ControllerRecord) {
  return !shouldPull(controller);
}

export function canCloseOrEnqueue(controller: ControllerRecord) {
  const stream: ReadableRecord = controller.stream;
  return !controller.isClosing && stream.state === 'readable';
}

export function desiredSize(controller: ControllerRecord) {
  const stream: ReadableRecord = controller.stream;
  switch (stream.state) {
    case 'errored':
      return null;
    case 'closed':
      return 0;
    default:
      return controller.highWaterMark - controller.queue.total;
  }
}

/** Closes either kind of controller, if it isn't closed. */
export function closeController(controller: ControllerRecord) {
  if (controller.isByteStream) {
    bytes.close(controller);
    return;
  }
  if (!canCloseOrEnqueue(controller)) return;
  controller.isClosing = true;
  if (controller.queue.length === 0) {
    controller.algorithms = undefined;
    closeStream(controller.stream);
  }
}

/** Gives either kind of controller a chunk, if it isn't closed. */
export function enqueue(controller: ControllerRecord, chunk) {
  if (controller.isByteStream) {
    bytes.enqueue(controller, chunk);
    return;
  }
  if (!canCloseOrEnqueue(controller)) return;
  const stream: ReadableRecord = controller.stream;
  const reader: ReaderRecord | undefined = stream.reader;
  if (reader?.requests.length > 0) {
    reader.requests.shift().chunk(chunk);
  } else {
    try {
      enqueueWithSize(controller.queue, chunk, controller.size(chunk));
    } catch (error) {
      controllerError(controller, error);
      throw error;
    }
  }
  pullIfNeeded(controller);
}

/** Makes either kind of stream fail, if it is still readable. */
export function controllerError(controller: ControllerRecord, error) {
  if (controller.stream.state !== 'readable') return;
  controller.reset();
  controller.queue.clear();
  controller.algorithms = undefined;
  errorStream(controller.stream, error);
}
