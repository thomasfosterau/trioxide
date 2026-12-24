// TransformStream (Streams Standard §6).

import {
  INTERNAL, custom, defineInterface, defineTransfer, extractHighWaterMark, extractSize, illegalConstructor,
  invalidState, invalidThis, invalidValue, optionalObject, promiseCallback, showAs,
} from 'internal/streams/common';
import {
  canCloseOrEnqueue, closeController, controllerError, createReadable, desiredSize, enqueue,
  hasBackpressure,
} from 'internal/streams/readable';
import { controllerErrorIfNeeded, createWritable } from 'internal/streams/writable';

let streamOf;

export class TransformStream {
  #own;

  static {
    streamOf = (value) => {
      if (value === null || typeof value !== 'object' || !(#own in value)) throw invalidThis('TransformStream');
      return value.#own;
    };
  }

  constructor(transformer = undefined, writableStrategy = undefined, readableStrategy = undefined) {
    if (transformer === INTERNAL) {
      this.#own = writableStrategy;
      return;
    }
    const given = optionalObject(transformer, 'transformer');
    const writing = writableStrategy === null ? {} : optionalObject(writableStrategy, 'writableStrategy');
    const reading = readableStrategy === null ? {} : optionalObject(readableStrategy, 'readableStrategy');
    const { readableType, writableType, start } = given;
    if (readableType !== undefined) {
      throw invalidValue(RangeError, 'property', 'transformer.readableType', readableType);
    }
    if (writableType !== undefined) {
      throw invalidValue(RangeError, 'property', 'transformer.writableType', writableType);
    }
    const readableMark = extractHighWaterMark(reading, 0);
    const readableSize = extractSize(reading);
    const writableMark = extractHighWaterMark(writing, 1);
    const writableSize = extractSize(writing);
    const started = Promise.withResolvers();
    const own = {
      object: this,
      readable: undefined,
      writable: undefined,
      controller: undefined,
      backpressure: true,
      change: Promise.withResolvers(),
    };
    this.#own = own;
    own.writable = createWritable({
      start: () => started.promise,
      write: (chunk) => write(own, chunk),
      close: () => finish(own, 'flush', own.controller.object, endReadable),
      abort: (reason) => finish(own, 'cancel', reason, failReadable),
    }, writableMark, writableSize);
    own.readable = createReadable(
      async () => {
        setBackpressure(own, false);
        return own.change.promise;
      },
      (reason) => finish(own, 'cancel', reason, failWritable),
      readableMark,
      readableSize,
      () => started.promise,
    );
    const controller = {
      object: undefined,
      stream: own,
      finished: undefined,
      algorithms: {
        transform: !given.transform
          ? async (chunk) => enqueueIn(own, chunk)
          : promiseCallback(given, 'transform', 'transformer', 2),
        flush: promiseCallback(given, 'flush', 'transformer', 1),
        cancel: promiseCallback(given, 'cancel', 'transformer', 1),
      },
    };
    controller.object = new TransformStreamDefaultController(INTERNAL, controller);
    own.controller = controller;
    started.resolve(start === undefined ? undefined : Reflect.apply(start, given, [controller.object]));
  }

  get readable() {
    return streamOf(this).readable.object;
  }

  get writable() {
    return streamOf(this).writable.object;
  }

  [custom](depth, options, inspect) {
    const { readable, writable, backpressure } = streamOf(this);
    return showAs('TransformStream', {
      readable: readable.object,
      writable: writable.object,
      backpressure,
    }, depth, options, inspect);
  }
}
defineInterface(TransformStream, ['readable', 'writable']);
defineTransfer(TransformStream);

/** One that only has two streams, which were transferred. */
export function joinStreams(readable, writable) {
  return new TransformStream(INTERNAL, { readable, writable, controller: undefined, backpressure: undefined });
}

function setBackpressure(stream, backpressure) {
  stream.change.resolve();
  stream.change = Promise.withResolvers();
  stream.backpressure = backpressure;
}

/** `TransformStreamErrorWritableAndUnblockWrite`. */
function errorWritable(stream, error) {
  stream.controller.algorithms = undefined;
  controllerErrorIfNeeded(stream.writable.controller, error);
  if (stream.backpressure) setBackpressure(stream, false);
}

function errorStream(stream, error) {
  controllerError(stream.readable.controller, error);
  errorWritable(stream, error);
}

function enqueueIn(stream, chunk) {
  const { readable } = stream;
  if (!canCloseOrEnqueue(readable.controller)) throw invalidState('Unable to enqueue');
  try {
    enqueue(readable.controller, chunk);
  } catch (error) {
    errorWritable(stream, error);
    throw readable.storedError;
  }
  if (hasBackpressure(readable.controller) !== stream.backpressure) setBackpressure(stream, true);
}

function write(stream, chunk) {
  if (!stream.backpressure) return transform(stream, chunk);
  return stream.change.promise.then(() => {
    const { state, storedError } = stream.writable;
    if (state === 'erroring') throw storedError;
    return transform(stream, chunk);
  });
}

async function transform(stream, chunk) {
  try {
    return await stream.controller.algorithms.transform(chunk, stream.controller.object);
  } catch (error) {
    errorStream(stream, error);
    throw error;
  }
}

/** Ends both sides, once: calls the transformer's `flush` or `cancel`, then `end`, which has the
 * error if that failed. */
function finish(stream, name, argument, end) {
  const { controller } = stream;
  if (controller.finished !== undefined) return controller.finished;
  const { promise, resolve, reject } = Promise.withResolvers();
  controller.finished = promise;
  const result = controller.algorithms[name](argument);
  controller.algorithms = undefined;
  result.then(
    () => {
      const failure = end(stream, argument, false);
      if (failure === undefined) resolve();
      else reject(failure.error);
    },
    (error) => {
      end(stream, error, true);
      reject(error);
    },
  );
  return promise;
}

function endReadable({ readable }, error, isFailed) {
  if (isFailed) controllerError(readable.controller, error);
  else if (readable.state === 'errored') return { error: readable.storedError };
  else closeController(readable.controller);
  return undefined;
}

function failReadable({ readable }, error, isFailed) {
  if (!isFailed && readable.state === 'errored') return { error: readable.storedError };
  controllerError(readable.controller, error);
  return undefined;
}

function failWritable(stream, error, isFailed) {
  const { writable } = stream;
  if (!isFailed && writable.state === 'errored') return { error: writable.storedError };
  controllerErrorIfNeeded(writable.controller, error);
  if (stream.backpressure) setBackpressure(stream, false);
  return undefined;
}

let controllerOf;

export class TransformStreamDefaultController {
  #own;

  static {
    controllerOf = (value) => {
      if (value === null || typeof value !== 'object' || !(#own in value)) {
        throw invalidThis('TransformStreamDefaultController');
      }
      return value.#own;
    };
  }

  constructor(key = undefined, own = undefined) {
    if (key !== INTERNAL) throw illegalConstructor();
    this.#own = own;
  }

  get desiredSize() {
    return desiredSize(controllerOf(this).stream.readable.controller);
  }

  enqueue(chunk = undefined) {
    enqueueIn(controllerOf(this).stream, chunk);
  }

  error(reason = undefined) {
    errorStream(controllerOf(this).stream, reason);
  }

  terminate() {
    const { stream } = controllerOf(this);
    closeController(stream.readable.controller);
    errorWritable(stream, invalidState('TransformStream has been terminated'));
  }

  [custom](depth, options, inspect) {
    const { stream } = controllerOf(this);
    return showAs('TransformStreamDefaultController', { stream: stream.object }, depth, options, inspect);
  }
}
defineInterface(TransformStreamDefaultController, ['desiredSize', 'enqueue', 'error', 'terminate']);
