// WritableStream and what belongs to it (Streams Standard §5).

import { invalidArgumentType } from 'internal/errors';
import {
  INTERNAL, Queue, custom, defineInterface, defineTransfer, enqueueWithSize, extractHighWaterMark, extractSize,
  illegalConstructor, invalidState, invalidThis, invalidValue, optionalObject, promiseCallback,
  setHandled, showAs, startCallback,
} from 'internal/streams/common';

/** What the queue has for a close. */
const CLOSE = Symbol('close');

let streamOf;
let writerOf;

export class WritableStream {
  #own;

  static {
    streamOf = (value) => (value !== null && typeof value === 'object' && #own in value ? value.#own : undefined);
  }

  constructor(sink = undefined, strategy = undefined) {
    if (sink === INTERNAL) {
      this.#own = strategy;
      strategy.object = this;
      return;
    }
    const underlying = optionalObject(sink, 'sink');
    const queuing = strategy === null ? {} : optionalObject(strategy, 'strategy');
    if (underlying.type !== undefined) throw invalidValue(RangeError, 'argument', 'type', underlying.type);
    const size = extractSize(queuing);
    const highWaterMark = extractHighWaterMark(queuing, 1);
    this.#own = createRecord();
    this.#own.object = this;
    setUpController(this.#own, {
      start: startCallback(underlying, 'sink'),
      write: promiseCallback(underlying, 'write', 'sink', 2),
      close: promiseCallback(underlying, 'close', 'sink', 0),
      abort: promiseCallback(underlying, 'abort', 'sink', 1),
    }, highWaterMark, size);
  }

  get locked() {
    return isLocked(check(this));
  }

  abort(reason = undefined) {
    const stream = streamOf(this);
    if (stream === undefined) return Promise.reject(invalidThis('WritableStream'));
    if (isLocked(stream)) return Promise.reject(invalidState('WritableStream is locked'));
    return abortStream(stream, reason);
  }

  close() {
    const stream = streamOf(this);
    if (stream === undefined) return Promise.reject(invalidThis('WritableStream'));
    if (isLocked(stream)) return Promise.reject(invalidState('WritableStream is locked'));
    if (isClosing(stream)) return Promise.reject(invalidState('Failure closing WritableStream'));
    return closeStream(stream);
  }

  getWriter() {
    return acquireWriter(check(this)).object;
  }

  [custom](depth, options, inspect) {
    const { state } = check(this);
    return showAs('WritableStream', { locked: this.locked, state }, depth, options, inspect);
  }
}
defineInterface(WritableStream, ['locked', 'abort', 'close', 'getWriter']);
defineTransfer(WritableStream);

export { streamOf as writableOf };

function check(value) {
  const stream = streamOf(value);
  if (stream === undefined) throw invalidThis('WritableStream');
  return stream;
}

function createRecord() {
  return {
    object: undefined,
    controller: undefined,
    state: 'writable',
    storedError: undefined,
    writer: undefined,
    writeRequests: new Queue(),
    inFlightWrite: undefined,
    closeRequest: undefined,
    inFlightClose: undefined,
    pendingAbort: undefined,
    backpressure: false,
    closing: undefined,
  };
}

/** `CreateWritableStream`. */
export function createWritable(algorithms, highWaterMark = 1, size = () => 1) {
  const stream = createRecord();
  new WritableStream(INTERNAL, stream);
  setUpController(stream, algorithms, highWaterMark, size);
  return stream;
}

export function isLocked(stream) {
  return stream.writer !== undefined;
}

/** `WritableStreamAbort`. */
export function abortStream(stream, givenReason) {
  if (stream.state === 'closed' || stream.state === 'errored') return Promise.resolve();
  let reason = givenReason;
  stream.controller.abortController.abort(reason);
  if (stream.state === 'closed' || stream.state === 'errored') return Promise.resolve();
  if (stream.pendingAbort !== undefined) return stream.pendingAbort.promise;
  const wasErroring = stream.state === 'erroring';
  if (wasErroring) reason = undefined;
  const abort = Promise.withResolvers();
  stream.pendingAbort = { ...abort, reason, wasErroring };
  if (!wasErroring) startErroring(stream, reason);
  return abort.promise;
}

function closeStream(stream) {
  if (stream.state === 'closed' || stream.state === 'errored') {
    return Promise.reject(invalidState('WritableStream is closed'));
  }
  const close = Promise.withResolvers();
  stream.closeRequest = close;
  const { writer } = stream;
  if (writer !== undefined && stream.backpressure && stream.state === 'writable') {
    writer.ready.resolve();
  }
  const { controller } = stream;
  controller.queue.push(CLOSE, 0);
  advance(controller);
  return close.promise;
}

/** `WritableStreamCloseQueuedOrInFlight`. */
export function isClosing(stream) {
  return stream.closeRequest !== undefined || stream.inFlightClose !== undefined;
}

function dealWithRejection(stream, error) {
  if (stream.state === 'writable') startErroring(stream, error);
  else finishErroring(stream);
}

function startErroring(stream, reason) {
  const { controller, writer } = stream;
  stream.state = 'erroring';
  stream.storedError = reason;
  if (writer !== undefined) ensureReadyRejected(writer, reason);
  if (stream.inFlightWrite === undefined && stream.inFlightClose === undefined && controller.isStarted) {
    finishErroring(stream);
  }
}

function finishErroring(stream) {
  stream.state = 'errored';
  stream.controller.queue.clear();
  while (stream.writeRequests.length > 0) stream.writeRequests.shift().reject(stream.storedError);
  const abort = stream.pendingAbort;
  if (abort === undefined) {
    rejectCloseAndClosed(stream);
    return;
  }
  stream.pendingAbort = undefined;
  if (abort.wasErroring) {
    abort.reject(stream.storedError);
    rejectCloseAndClosed(stream);
    return;
  }
  const { controller } = stream;
  const { abort: algorithm } = controller.algorithms;
  clearAlgorithms(controller);
  algorithm(abort.reason).then(
    () => {
      abort.resolve();
      rejectCloseAndClosed(stream);
    },
    (error) => {
      abort.reject(error);
      rejectCloseAndClosed(stream);
    },
  );
}

function rejectCloseAndClosed(stream) {
  if (stream.closeRequest !== undefined) {
    stream.closeRequest.reject(stream.storedError);
    stream.closeRequest = undefined;
  }
  stream.closing?.reject(stream.storedError);
  if (stream.writer !== undefined) {
    stream.writer.closed.reject(stream.storedError);
    setHandled(stream.writer.closed.promise);
  }
}

/** A promise that settles once a stream is closed or fails, whoever writes to it. */
export function whenClosed(object) {
  const stream = streamOf(object);
  if (stream.state === 'closed') return Promise.resolve();
  if (stream.state === 'errored') return Promise.reject(stream.storedError);
  stream.closing ??= Promise.withResolvers();
  return stream.closing.promise;
}

function finishInFlightWrite(stream, error, isFailed) {
  const write = stream.inFlightWrite;
  stream.inFlightWrite = undefined;
  if (isFailed) {
    write.reject(error);
    dealWithRejection(stream, error);
  } else {
    write.resolve();
  }
}

function finishInFlightClose(stream) {
  stream.inFlightClose.resolve();
  stream.inFlightClose = undefined;
  if (stream.state === 'erroring') {
    stream.storedError = undefined;
    if (stream.pendingAbort !== undefined) {
      stream.pendingAbort.resolve();
      stream.pendingAbort = undefined;
    }
  }
  stream.state = 'closed';
  stream.closing?.resolve();
  if (stream.writer !== undefined) stream.writer.closed.resolve();
}

function finishInFlightCloseWithError(stream, error) {
  stream.inFlightClose.reject(error);
  stream.inFlightClose = undefined;
  if (stream.pendingAbort !== undefined) {
    stream.pendingAbort.reject(error);
    stream.pendingAbort = undefined;
  }
  dealWithRejection(stream, error);
}

function updateBackpressure(stream, backpressure) {
  const { writer } = stream;
  if (writer !== undefined && backpressure !== stream.backpressure) {
    if (backpressure) writer.ready = pending();
    else writer.ready.resolve();
  }
  stream.backpressure = backpressure;
}

/** A promise with its functions, and whether they were called. */
function pending() {
  const own = Promise.withResolvers();
  const result = {
    promise: own.promise,
    isPending: true,
    resolve(value) {
      result.isPending = false;
      own.resolve(value);
    },
    reject(error) {
      result.isPending = false;
      own.reject(error);
    },
  };
  return result;
}

function rejected(error) {
  const own = pending();
  own.reject(error);
  setHandled(own.promise);
  return own;
}

function resolved() {
  const own = pending();
  own.resolve();
  return own;
}

export class WritableStreamDefaultWriter {
  #own;

  static {
    writerOf = (value) => (value !== null && typeof value === 'object' && #own in value ? value.#own : undefined);
  }

  constructor(stream) {
    const own = streamOf(stream);
    if (own === undefined) throw invalidArgumentType('stream', 'an instance of WritableStream', stream);
    if (isLocked(own)) throw invalidState('WritableStream is locked');
    const writer = { object: this, stream: own, closed: pending(), ready: undefined };
    this.#own = writer;
    own.writer = writer;
    switch (own.state) {
      case 'writable':
        writer.ready = !isClosing(own) && own.backpressure ? pending() : resolved();
        break;
      case 'erroring':
        writer.ready = rejected(own.storedError);
        break;
      case 'closed':
        writer.ready = resolved();
        writer.closed.resolve();
        break;
      default:
        writer.ready = rejected(own.storedError);
        writer.closed = rejected(own.storedError);
    }
  }

  get closed() {
    const writer = writerOf(this);
    if (writer === undefined) return Promise.reject(invalidThis('WritableStreamDefaultWriter'));
    return writer.closed.promise;
  }

  get desiredSize() {
    const writer = writerOf(this);
    if (writer === undefined) throw invalidThis('WritableStreamDefaultWriter');
    if (writer.stream === undefined) throw invalidState('Writer is not bound to a WritableStream');
    return desiredSizeOf(writer.stream);
  }

  get ready() {
    const writer = writerOf(this);
    if (writer === undefined) return Promise.reject(invalidThis('WritableStreamDefaultWriter'));
    return writer.ready.promise;
  }

  abort(reason = undefined) {
    const writer = writerOf(this);
    if (writer === undefined) return Promise.reject(invalidThis('WritableStreamDefaultWriter'));
    if (writer.stream === undefined) return Promise.reject(invalidState('Writer is not bound to a WritableStream'));
    return abortStream(writer.stream, reason);
  }

  close() {
    const writer = writerOf(this);
    if (writer === undefined) return Promise.reject(invalidThis('WritableStreamDefaultWriter'));
    if (writer.stream === undefined) return Promise.reject(invalidState('Writer is not bound to a WritableStream'));
    if (isClosing(writer.stream)) return Promise.reject(invalidState('Failure to close WritableStream'));
    return closeStream(writer.stream);
  }

  releaseLock() {
    const writer = writerOf(this);
    if (writer === undefined) throw invalidThis('WritableStreamDefaultWriter');
    if (writer.stream !== undefined) releaseWriter(writer);
  }

  write(chunk = undefined) {
    const writer = writerOf(this);
    if (writer === undefined) return Promise.reject(invalidThis('WritableStreamDefaultWriter'));
    if (writer.stream === undefined) return Promise.reject(invalidState('Writer is not bound to a WritableStream'));
    return writeTo(writer, chunk);
  }

  [custom](depth, options, inspect) {
    const { stream, closed, ready } = writerOf(this);
    return showAs('WritableStreamDefaultWriter', {
      stream: stream?.object,
      close: closed.promise,
      ready: ready.promise,
      desiredSize: this.desiredSize,
    }, depth, options, inspect);
  }
}
defineInterface(WritableStreamDefaultWriter, [
  'closed', 'desiredSize', 'ready', 'abort', 'close', 'releaseLock', 'write',
]);

export function acquireWriter(stream) {
  return writerOf(new WritableStreamDefaultWriter(stream.object));
}

function desiredSizeOf(stream) {
  switch (stream.state) {
    case 'errored':
    case 'erroring':
      return null;
    case 'closed':
      return 0;
    default:
      return desiredSize(stream.controller);
  }
}

/** `WritableStreamDefaultWriterCloseWithErrorPropagation`. */
export function closeWriter({ stream }) {
  if (isClosing(stream) || stream.state === 'closed') return Promise.resolve();
  if (stream.state === 'errored') return Promise.reject(stream.storedError);
  return closeStream(stream);
}

function ensureReadyRejected(writer, error) {
  if (writer.ready.isPending) writer.ready.reject(error);
  else writer.ready = rejected(error);
  setHandled(writer.ready.promise);
}

/** `WritableStreamDefaultWriterRelease`. */
export function releaseWriter(writer) {
  const error = invalidState('Writer has been released');
  ensureReadyRejected(writer, error);
  if (writer.closed.isPending) writer.closed.reject(error);
  else writer.closed = rejected(error);
  setHandled(writer.closed.promise);
  writer.stream.writer = undefined;
  writer.stream = undefined;
}

/** `WritableStreamDefaultWriterWrite`. */
export function writeTo(writer, chunk) {
  const { stream } = writer;
  const { controller } = stream;
  const size = chunkSize(controller, chunk);
  if (stream !== writer.stream) return Promise.reject(invalidState('Mismatched WritableStreams'));
  if (stream.state === 'errored') return Promise.reject(stream.storedError);
  if (isClosing(stream) || stream.state === 'closed') {
    return Promise.reject(invalidState('WritableStream is closed'));
  }
  if (stream.state === 'erroring') return Promise.reject(stream.storedError);
  const write = Promise.withResolvers();
  stream.writeRequests.push(write, 0);
  controllerWrite(controller, chunk, size);
  return write.promise;
}

let controllerOf;

export class WritableStreamDefaultController {
  #own;

  static {
    controllerOf = (value) => {
      if (value === null || typeof value !== 'object' || !(#own in value)) {
        throw invalidThis('WritableStreamDefaultController');
      }
      return value.#own;
    };
  }

  constructor(key = undefined, own = undefined) {
    if (key !== INTERNAL) throw illegalConstructor();
    this.#own = own;
  }

  get signal() {
    return controllerOf(this).abortController.signal;
  }

  error(error = undefined) {
    const controller = controllerOf(this);
    if (controller.stream.state === 'writable') controllerError(controller, error);
  }

  [custom](depth, options, inspect) {
    const { stream } = controllerOf(this);
    return showAs('WritableStreamDefaultController', { stream: stream.object }, depth, options, inspect);
  }
}
defineInterface(WritableStreamDefaultController, ['signal', 'error']);

function setUpController(stream, algorithms, highWaterMark, size) {
  const controller = {
    object: undefined,
    stream,
    queue: new Queue(),
    abortController: new AbortController(),
    isStarted: false,
    size,
    highWaterMark,
    algorithms,
  };
  controller.object = new WritableStreamDefaultController(INTERNAL, controller);
  stream.controller = controller;
  updateBackpressure(stream, desiredSize(controller) <= 0);
  const started = algorithms.start(controller.object);
  Promise.resolve(started).then(
    () => {
      controller.isStarted = true;
      advance(controller);
    },
    (error) => {
      controller.isStarted = true;
      dealWithRejection(stream, error);
    },
  );
}

function clearAlgorithms(controller) {
  controller.algorithms = undefined;
  controller.size = undefined;
}

function chunkSize(controller, chunk) {
  if (controller.size === undefined) return 1;
  try {
    return controller.size(chunk);
  } catch (error) {
    controllerErrorIfNeeded(controller, error);
    return 1;
  }
}

function desiredSize(controller) {
  return controller.highWaterMark - controller.queue.total;
}

function controllerWrite(controller, chunk, size) {
  const { stream } = controller;
  try {
    enqueueWithSize(controller.queue, chunk, size);
  } catch (error) {
    controllerErrorIfNeeded(controller, error);
    return;
  }
  if (!isClosing(stream) && stream.state === 'writable') {
    updateBackpressure(stream, desiredSize(controller) <= 0);
  }
  advance(controller);
}

/** `WritableStreamDefaultControllerAdvanceQueueIfNeeded`. */
function advance(controller) {
  const { stream, queue } = controller;
  if (!controller.isStarted || stream.inFlightWrite !== undefined) return;
  if (stream.state === 'erroring') {
    finishErroring(stream);
    return;
  }
  if (queue.length === 0) return;
  const value = queue.peek();
  if (value === CLOSE) processClose(controller);
  else processWrite(controller, value);
}

export function controllerErrorIfNeeded(controller, error) {
  if (controller.stream.state === 'writable') controllerError(controller, error);
}

function processClose(controller) {
  const { stream } = controller;
  stream.inFlightClose = stream.closeRequest;
  stream.closeRequest = undefined;
  controller.queue.shift();
  const closed = controller.algorithms.close();
  clearAlgorithms(controller);
  closed.then(
    () => finishInFlightClose(stream),
    (error) => finishInFlightCloseWithError(stream, error),
  );
}

function processWrite(controller, chunk) {
  const { stream } = controller;
  stream.inFlightWrite = stream.writeRequests.shift();
  controller.algorithms.write(chunk, controller.object).then(
    () => {
      finishInFlightWrite(stream);
      controller.queue.shift();
      if (!isClosing(stream) && stream.state === 'writable') {
        updateBackpressure(stream, desiredSize(controller) <= 0);
      }
      advance(controller);
    },
    (error) => {
      if (stream.state === 'writable') clearAlgorithms(controller);
      finishInFlightWrite(stream, error, true);
    },
  );
}

function controllerError(controller, error) {
  clearAlgorithms(controller);
  startErroring(controller.stream, error);
}
