// The controller of a stream of bytes (Streams Standard §4.7 and §4.8). Its reader can bring its
// own buffer (BYOB) for the source to fill.

import { invalidArgumentType } from 'internal/errors';
import {
  ControllerRecord, INTERNAL, ReadableRecord, ReaderRecord, custom, defineInterface, illegalConstructor, invalidState, invalidThis,
  invalidValue, showAs,
} from 'internal/streams/common';
import { closeStream, controllerError, desiredSize, pullFrom, start } from 'internal/streams/readable';

const VIEWS = 'an instance of Buffer, TypedArray, or DataView';

let requestOf;

export class ReadableStreamBYOBRequest {
  #own;

  static {
    requestOf = (value) => {
      if (value === null || typeof value !== 'object' || !(#own in value)) {
        throw invalidThis('ReadableStreamBYOBRequest');
      }
      return value.#own;
    };
  }

  constructor(key = undefined, own = undefined) {
    if (key !== INTERNAL) throw illegalConstructor();
    this.#own = own;
  }

  get view() {
    return requestOf(this).view;
  }

  respond(bytesWritten) {
    const { controller, view } = requestOf(this);
    if (controller === undefined) throw invalidState('This BYOB request has been invalidated');
    if (view.byteLength === 0 || view.buffer.byteLength === 0) {
      throw invalidState('Viewed ArrayBuffer is detached');
    }
    respond(controller, bytesWritten);
  }

  respondWithNewView(view) {
    const { controller } = requestOf(this);
    if (controller === undefined) throw invalidState('This BYOB request has been invalidated');
    if (!ArrayBuffer.isView(view)) throw invalidArgumentType('view', VIEWS, view);
    if (view.buffer.detached) throw invalidState('Viewed ArrayBuffer is detached');
    respondWithNewView(controller, view);
  }

  [custom](depth, options, inspect) {
    const { view, controller } = requestOf(this);
    return showAs('ReadableStreamBYOBRequest', { view, controller: controller?.object }, depth, options, inspect);
  }
}
defineInterface(ReadableStreamBYOBRequest, ['view', 'respond', 'respondWithNewView']);

let controllerOf;

export class ReadableByteStreamController {
  #own;

  static {
    controllerOf = (value) => {
      if (value === null || typeof value !== 'object' || !(#own in value)) {
        throw invalidThis('ReadableByteStreamController');
      }
      return value.#own;
    };
  }

  constructor(key = undefined, own = undefined) {
    if (key !== INTERNAL) throw illegalConstructor();
    this.#own = own;
  }

  get byobRequest() {
    const controller: ByteController = controllerOf(this);
    const [first] = controller.pending;
    if (controller.request === null && first !== undefined) {
      const view = new Uint8Array(first.buffer, first.byteOffset + first.filled, first.byteLength - first.filled);
      controller.request = { controller, view };
      controller.requestObject = new ReadableStreamBYOBRequest(INTERNAL, controller.request);
    }
    return controller.request === null ? null : controller.requestObject;
  }

  get desiredSize() {
    return desiredSize(controllerOf(this));
  }

  close() {
    const controller: ByteController = controllerOf(this);
    if (controller.isClosing) throw invalidState('Controller is already closed');
    if (controller.stream.state !== 'readable') throw invalidState('ReadableStream is already closed');
    close(controller);
  }

  enqueue(chunk) {
    const controller: ByteController = controllerOf(this);
    if (!ArrayBuffer.isView(chunk)) throw invalidArgumentType('buffer', VIEWS, chunk);
    if (chunk.byteLength === 0 || chunk.buffer.byteLength === 0) {
      throw invalidState('chunk ArrayBuffer is zero-length or detached');
    }
    if (controller.isClosing) throw invalidState('Controller is already closed');
    if (controller.stream.state !== 'readable') throw invalidState('ReadableStream is already closed');
    enqueue(controller, chunk);
  }

  error(error = undefined) {
    controllerError(controllerOf(this), error);
  }

  [custom](depth, options, inspect) {
    controllerOf(this);
    return showAs('ReadableByteStreamController', {}, depth, options, inspect);
  }
}
defineInterface(ReadableByteStreamController, ['byobRequest', 'desiredSize', 'close', 'enqueue', 'error']);

class ByteController extends ControllerRecord {
  request = null;
  requestObject = undefined;
  /** The buffers to fill, in order: `[[pendingPullIntos]]`. */
  pending = [];

  // Its queue has pieces of buffers: `{ buffer, byteOffset, byteLength }`.
  constructor(stream, algorithms, highWaterMark, autoAllocateChunkSize) {
    super(stream, algorithms, highWaterMark, true);
    this.autoAllocateChunkSize = autoAllocateChunkSize;
  }

  pull(request) {
    pull(this, request);
  }

  reset() {
    invalidateRequest(this);
    this.pending = [];
  }

  release() {
    if (this.pending.length > 0) {
      this.pending[0].type = 'none';
      this.pending.length = 1;
    }
  }
}

export function setUp(stream: ReadableRecord, algorithms, highWaterMark, autoAllocateChunkSize) {
  const controller = new ByteController(stream, algorithms, highWaterMark, autoAllocateChunkSize);
  controller.object = new ReadableByteStreamController(INTERNAL, controller);
  stream.controller = controller;
  start(controller, pullIfNeeded);
}

function pullIfNeeded(controller: ByteController) {
  const stream: ReadableRecord = controller.stream;
  if (stream.state !== 'readable' || controller.isClosing || !controller.isStarted) return;
  if (stream.reader?.requests.length > 0 || desiredSize(controller) > 0) pullFrom(controller, pullIfNeeded);
}

function invalidateRequest(controller: ByteController) {
  if (controller.request === null) return;
  controller.request.controller = undefined;
  controller.request.view = null;
  controller.request = null;
}

/** `ReadableByteStreamControllerClose`. */
export function close(controller: ByteController) {
  const { pending, queue } = controller;
  const stream: ReadableRecord = controller.stream;
  if (controller.isClosing || stream.state !== 'readable') return;
  if (queue.total > 0) {
    controller.isClosing = true;
    return;
  }
  if (pending.length > 0 && pending[0].filled % pending[0].elementSize !== 0) {
    const error = invalidState('Partial read');
    controllerError(controller, error);
    throw error;
  }
  controller.algorithms = undefined;
  closeStream(stream);
}

/** Tells a reader that waits with its own buffer that the stream has closed. */
export function respondToClose(controller: ByteController) {
  if (controller.pending.length > 0) respond(controller, 0);
}

function enqueuePiece(controller: ByteController, buffer, byteOffset, byteLength) {
  controller.queue.push({ buffer, byteOffset, byteLength }, byteLength);
}

function enqueueDetached(controller: ByteController, first) {
  if (first.filled > 0) {
    const { buffer, byteOffset, filled } = first;
    enqueuePiece(controller, buffer.slice(byteOffset, byteOffset + filled), 0, filled);
  }
  controller.pending.shift();
}

/** `ReadableByteStreamControllerEnqueue`. */
export function enqueue(controller: ByteController, chunk) {
  const stream: ReadableRecord = controller.stream;
  if (controller.isClosing || stream.state !== 'readable') return;
  const { byteOffset, byteLength } = chunk;
  const buffer = chunk.buffer.transfer();
  const [first] = controller.pending;
  if (first !== undefined) {
    if (first.buffer.detached) throw invalidState('Destination ArrayBuffer is detached');
    invalidateRequest(controller);
    first.buffer = first.buffer.transfer();
    if (first.type === 'none') enqueueDetached(controller, first);
  }
  const reader: ReaderRecord | undefined = stream.reader;
  if (reader !== undefined && !reader.isBYOB) {
    while (reader.requests.length > 0 && controller.queue.total > 0) {
      reader.requests.shift().chunk(dequeue(controller));
    }
    if (reader.requests.length === 0) {
      enqueuePiece(controller, buffer, byteOffset, byteLength);
    } else {
      if (controller.pending.length > 0) controller.pending.shift();
      reader.requests.shift().chunk(new Uint8Array(buffer, byteOffset, byteLength));
    }
  } else if (reader !== undefined) {
    enqueuePiece(controller, buffer, byteOffset, byteLength);
    for (const filled of fillFromQueue(controller)) commit(stream, filled);
  } else {
    enqueuePiece(controller, buffer, byteOffset, byteLength);
  }
  pullIfNeeded(controller);
}

/** Takes the first piece of the queue, as bytes. */
function dequeue(controller: ByteController) {
  const { buffer, byteOffset, byteLength } = controller.queue.shift();
  handleDrain(controller);
  return new Uint8Array(buffer, byteOffset, byteLength);
}

function handleDrain(controller: ByteController) {
  if (controller.queue.total === 0 && controller.isClosing) {
    controller.algorithms = undefined;
    closeStream(controller.stream);
  } else {
    pullIfNeeded(controller);
  }
}

function pull(controller: ByteController, request) {
  if (controller.queue.total > 0) {
    request.chunk(dequeue(controller));
    return;
  }
  const { autoAllocateChunkSize: size } = controller;
  if (size !== undefined) {
    let buffer;
    try {
      buffer = new ArrayBuffer(size);
    } catch (error) {
      request.error(error);
      return;
    }
    controller.pending.push({
      buffer, byteOffset: 0, byteLength: size, filled: 0, least: 1, elementSize: 1, View: Uint8Array, type: 'default',
    });
  }
  controller.stream.reader.requests.push(request);
  pullIfNeeded(controller);
}

/** `ReadableByteStreamControllerPullInto`. */
export function pullInto(controller: ByteController, view, min, request) {
  const stream: ReadableRecord = controller.stream;
  const elementSize = view.BYTES_PER_ELEMENT ?? 1;
  const View = view.constructor;
  const { byteOffset, byteLength } = view;
  let buffer;
  try {
    buffer = view.buffer.transfer();
  } catch (error) {
    request.error(error);
    return;
  }
  const own = { buffer, byteOffset, byteLength, filled: 0, least: min * elementSize, elementSize, View, type: 'byob' };
  if (controller.pending.length > 0) {
    controller.pending.push(own);
    stream.reader.requests.push(request);
    return;
  }
  if (stream.state === 'closed') {
    request.close(new View(own.buffer, own.byteOffset, 0));
    return;
  }
  if (controller.queue.total > 0) {
    if (fill(controller, own)) {
      const filled = toView(own);
      handleDrain(controller);
      request.chunk(filled);
      return;
    }
    if (controller.isClosing) {
      const error = invalidState('ReadableStream closed');
      controllerError(controller, error);
      request.error(error);
      return;
    }
  }
  controller.pending.push(own);
  stream.reader.requests.push(request);
  pullIfNeeded(controller);
}

function toView({ buffer, byteOffset, filled, elementSize, View }) {
  const own = buffer.transfer();
  // By `globalThis`, so streams don't bring `Buffer` into every program.
  if (View === globalThis.Buffer) return View.from(own, byteOffset, filled);
  return new View(own, byteOffset, filled / elementSize);
}

/** Fills a reader's buffer from the queue. The result is whether it has enough. */
function fill({ queue }, own) {
  const most = Math.min(queue.total, own.byteLength - own.filled);
  let left = most;
  let isReady = false;
  const aligned = own.filled + most - ((own.filled + most) % own.elementSize);
  if (aligned >= own.least) {
    left = aligned - own.filled;
    isReady = true;
  }
  while (left > 0) {
    const piece = queue.peek();
    const count = Math.min(left, piece.byteLength);
    const target = new Uint8Array(own.buffer, own.byteOffset + own.filled, count);
    target.set(new Uint8Array(piece.buffer, piece.byteOffset, count));
    if (piece.byteLength === count) {
      queue.shift();
    } else {
      const rest = piece.byteLength - count;
      queue.replace({ buffer: piece.buffer, byteOffset: piece.byteOffset + count, byteLength: rest }, rest);
    }
    own.filled += count;
    left -= count;
  }
  return isReady;
}

/** The buffers that the queue has enough for. */
function fillFromQueue(controller: ByteController) {
  const filled = [];
  while (controller.pending.length > 0 && controller.queue.total > 0) {
    if (!fill(controller, controller.pending[0])) break;
    filled.push(controller.pending.shift());
  }
  return filled;
}

function commit(stream: ReadableRecord, own) {
  const request = stream.reader.requests.shift();
  const view = toView(own);
  if (stream.state === 'closed') request.close(own.type === 'default' ? undefined : view);
  else request.chunk(view);
}

function respond(controller: ByteController, bytesWritten) {
  const [first] = controller.pending;
  const count = +bytesWritten;
  if (Number.isNaN(count) || count < 0) {
    throw invalidValue(TypeError, 'argument', 'bytesWritten', bytesWritten);
  }
  if (controller.stream.state === 'closed') {
    if (count !== 0) throw invalidValue(TypeError, 'argument', 'bytesWritten', bytesWritten);
  } else {
    if (count === 0) throw invalidValue(TypeError, 'argument', 'bytesWritten', bytesWritten);
    if (first.filled + count > first.byteLength) {
      throw invalidValue(RangeError, 'argument', 'bytesWritten', bytesWritten);
    }
  }
  first.buffer = first.buffer.transfer();
  respondWith(controller, count);
}

function respondWithNewView(controller: ByteController, view) {
  const [first] = controller.pending;
  const { buffer, byteLength, byteOffset } = view;
  if (controller.stream.state === 'closed') {
    if (byteLength !== 0) throw invalidState('View is not zero-length');
  } else if (byteLength === 0) {
    throw invalidState('View is zero-length');
  }
  if (
    first.byteOffset + first.filled !== byteOffset
    || first.filled + byteLength > first.byteLength
    || first.buffer.byteLength !== buffer.byteLength
  ) {
    throw invalidValue(RangeError, 'argument', 'view', view);
  }
  first.buffer = buffer.transfer();
  respondWith(controller, byteLength);
}

function respondWith(controller: ByteController, count) {
  const { pending } = controller;
  const stream: ReadableRecord = controller.stream;
  const [first] = pending;
  invalidateRequest(controller);
  if (stream.state === 'closed') {
    if (first.type === 'none') pending.shift();
    if (stream.reader?.isBYOB) {
      while (stream.reader.requests.length > 0) commit(stream, pending.shift());
    }
  } else {
    respondWhileReadable(controller, count, first);
  }
  pullIfNeeded(controller);
}

function respondWhileReadable(controller: ByteController, count, first) {
  const stream: ReadableRecord = controller.stream;
  first.filled += count;
  if (first.type === 'none') {
    enqueueDetached(controller, first);
    for (const filled of fillFromQueue(controller)) commit(stream, filled);
    return;
  }
  if (first.filled < first.least) return;
  controller.pending.shift();
  const rest = first.filled % first.elementSize;
  if (rest > 0) {
    const end = first.byteOffset + first.filled;
    enqueuePiece(controller, first.buffer.slice(end - rest, end), 0, rest);
    first.filled -= rest;
  }
  const filled = fillFromQueue(controller);
  commit(stream, first);
  for (const own of filled) commit(stream, own);
}
