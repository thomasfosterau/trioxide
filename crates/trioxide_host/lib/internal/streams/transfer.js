// Streams that move to another port or thread (Streams Standard §8.2, "Transferable streams"). The
// original stays where it is, and what goes through it goes through a pair of message ports too.

import { MessageChannel, setPortsWithin } from 'internal/messaging';
import { provide } from 'internal/optional';
import { setHandled } from 'internal/streams/common';
import {
  closeController, controllerError, createReadable, enqueue, pipe, readableOf,
} from 'internal/streams/readable';
import { joinStreams } from 'internal/streams/transform';
import { controllerErrorIfNeeded, createWritable, isLocked, writableOf } from 'internal/streams/writable';

/** Of a stream that was transferred: the port it uses, and the one of the original until that has it */
const links = new WeakMap();

function listen(port, listener, fail) {
  port.onmessage = ({ data }) => listener(data);
  port.onmessageerror = () => {
    const error = new DOMException('Internal transferred ReadableStream error', 'DataCloneError');
    port.postMessage({ type: 'error', value: error });
    fail(error);
    port.close();
  };
  // Only one that is in use keeps the program running.
  port.unref();
}

/** `PackAndPostMessageHandlingError`. */
function post(port, type, value) {
  try {
    port.postMessage({ type, value });
  } catch (error) {
    port.postMessage({ type: 'error', value: error });
    throw error;
  }
}

async function end(port, reason) {
  try {
    post(port, 'error', reason);
  } finally {
    port.close();
  }
}

/** `SetUpCrossRealmTransformReadable`: a stream of what comes from a port. */
function readFrom(port, isReferenced, highWaterMark) {
  let refers = isReferenced;
  const stream = createReadable(
    async () => {
      if (refers) port.ref();
      refers = false;
      port.postMessage({ type: 'pull' });
    },
    (reason) => end(port, reason),
    highWaterMark,
  );
  listen(port, ({ type, value }) => {
    if (type === 'chunk') {
      enqueue(stream.controller, value);
      return;
    }
    if (type === 'close') closeController(stream.controller);
    else controllerError(stream.controller, value);
    port.close();
  }, (error) => controllerError(stream.controller, error));
  return stream;
}

/** `SetUpCrossRealmTransformWritable`: a stream that sends its chunks to a port. */
function writeTo(port, isReferenced) {
  let refers = isReferenced;
  let backpressure = Promise.withResolvers();
  const stream = createWritable({
    start() {},
    async write(chunk) {
      if (refers) port.ref();
      refers = false;
      await backpressure.promise;
      backpressure = Promise.withResolvers();
      try {
        post(port, 'chunk', chunk);
      } catch (error) {
        port.close();
        throw error;
      }
    },
    async close() {
      port.postMessage({ type: 'close' });
      port.close();
    },
    abort: (reason) => end(port, reason),
  });
  listen(port, ({ type, value }) => {
    if (type === 'error') controllerErrorIfNeeded(stream.controller, value);
    backpressure.resolve();
  }, (error) => controllerErrorIfNeeded(stream.controller, error));
  return stream;
}

/** Remembers the ports of what a stream is transferred to. */
function link(stream, port, original) {
  links.set(stream.object, { port, original });
  setPortsWithin(stream.object, [port]);
  return stream;
}

const linkReadable = (port, original) => link(readFrom(port, true, 0), port, original);
const linkWritable = (port, original) => link(writeTo(port, true), port, original);

function transfer(name, isStreamLocked, create) {
  if (isStreamLocked) throw new DOMException(`Cannot transfer a locked ${name}`, 'DataCloneError');
  const { port1, port2 } = new MessageChannel();
  return create(port2, port1);
}

const transferReadable = ({ reader }) => transfer('ReadableStream', reader !== undefined, linkReadable);
const transferWritable = (stream) => transfer('WritableStream', isLocked(stream), linkWritable);

const moveReadable = (stream, copy) => (
  setHandled(pipe(stream, writeTo(links.get(copy.object).original, false), false, false, false)));
const moveWritable = (stream, copy) => (
  setHandled(pipe(readFrom(links.get(copy.object).original, false, 1), stream, false, false, false)));

/** The port of a stream for another thread, or what ended the stream before anyone had it. */
function send({ object, state, storedError }, isLive) {
  return isLive ? { port: links.get(object).port } : { state, storedError };
}

const partsOf = ({ readable, writable }) => [readableOf(readable), writableOf(writable)];

// Imported by what it imports, so this can't use that yet.
provide('streams/transfer', {
  ReadableStream: {
    transfer: (object) => transferReadable(readableOf(object)).object,
    move: (object, copy) => moveReadable(readableOf(object), readableOf(copy)),
    send(object) {
      const stream = readableOf(object);
      return send(stream, stream.state === 'readable');
    },
    receive({ port, state, storedError }) {
      if (port !== undefined) return linkReadable(port).object;
      const stream = createReadable(async () => {}, async () => {});
      if (state === 'closed') closeController(stream.controller);
      else controllerError(stream.controller, storedError);
      return stream.object;
    },
  },
  WritableStream: {
    transfer: (object) => transferWritable(writableOf(object)).object,
    move: (object, copy) => moveWritable(writableOf(object), writableOf(copy)),
    send(object) {
      const stream = writableOf(object);
      return send(stream, stream.state === 'writable');
    },
    receive({ port, storedError }) {
      if (port !== undefined) return linkWritable(port).object;
      const nothing = async () => {};
      const stream = createWritable({ start() {}, write: nothing, close: nothing, abort: nothing });
      controllerErrorIfNeeded(stream.controller, storedError);
      return stream.object;
    },
  },
  TransformStream: {
    transfer(object) {
      const [readable, writable] = partsOf(object);
      const copy = joinStreams(transferReadable(readable), transferWritable(writable));
      setPortsWithin(copy, [links.get(copy.readable).port, links.get(copy.writable).port]);
      return copy;
    },
    move(object, copy) {
      const [readable, writable] = partsOf(object);
      const [readableCopy, writableCopy] = partsOf(copy);
      moveReadable(readable, readableCopy);
      moveWritable(writable, writableCopy);
    },
    send: ({ readable, writable }) => ({ readable, writable }),
    receive: (parts) => joinStreams(...partsOf(parts)),
  },
});
