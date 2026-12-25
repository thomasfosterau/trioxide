// What Node's streams have in common with web streams: `toWeb`, `fromWeb`, and both in one pipeline.

import { Buffer } from 'buffer';
import {
  AbortError, checkBoolean, checkObject, codedError, invalidArgumentType, invalidArgumentValue,
} from 'internal/errors';
import { provide } from 'internal/optional';
import { ReadableStream, whenClosed as whenReadableClosed } from 'internal/streams/readable';
import { WritableStream, whenClosed as whenWritableClosed } from 'internal/streams/writable';
import { Duplex, Readable, Writable, finished } from 'stream';

const nop = () => {};
const prematureClose = () => codedError(Error, 'ERR_STREAM_PREMATURE_CLOSE', 'Premature close');

const isNodeStream = (value) => typeof value.on === 'function';

const isReadableStream = (value) =>
  Boolean(value) && !isNodeStream(value) &&
  typeof value.pipeThrough === 'function' && typeof value.getReader === 'function';

const isWritableStream = (value) =>
  Boolean(value) && !isNodeStream(value) &&
  typeof value.getWriter === 'function' && typeof value.abort === 'function';

const isTransformStream = (value) =>
  Boolean(value) && !isNodeStream(value) &&
  typeof value.readable === 'object' && typeof value.writable === 'object';

/** Whether a value has a readable and a writable web stream, as `TransformStream` does. */
const isPair = (value) => isReadableStream(value?.readable) && isWritableStream(value?.writable);

/** Whether a stream of Node's can still be read. */
const canRead = (stream) =>
  !stream.destroyed && Boolean(stream.readable) && !stream._readableState?.endEmitted;

const canWrite = (stream) =>
  !stream.destroyed && Boolean(stream.writable) && !stream.writableEnded;

function destroy(stream, error) {
  if (stream.destroyed) return;
  stream.destroy(error ?? (canRead(stream) || canWrite(stream) ? new AbortError() : undefined));
}

function reasonFor(error) {
  return error?.code === 'ERR_STREAM_PREMATURE_CLOSE' ? new AbortError(undefined, { cause: error }) : error;
}

function writableToWeb(stream) {
  if (typeof stream?.write !== 'function' || typeof stream.on !== 'function') {
    throw invalidArgumentType('streamWritable', 'an stream.Writable', stream);
  }
  if (!canWrite(stream)) {
    const closed = new WritableStream();
    closed.close();
    return closed;
  }
  let controller;
  let drained;
  let closed;
  const forget = finished(stream, (failure) => {
    const error = reasonFor(failure);
    forget();
    // One may still come, and nothing listens for it any more.
    stream.on('error', nop);
    if (error != null) {
      drained?.reject(error);
      closed?.reject(error);
      closed = undefined;
      controller.error(error);
    } else if (closed !== undefined) {
      closed.resolve();
      closed = undefined;
    } else {
      controller.error(new AbortError());
    }
  });
  stream.on('drain', () => drained?.resolve());

  return new WritableStream({
    start(own) {
      controller = own;
    },
    async write(chunk) {
      if (!stream.writableNeedDrain && stream.write(chunk)) return;
      drained = Promise.withResolvers();
      try {
        await drained.promise;
      } finally {
        drained = undefined;
      }
    },
    abort(reason) {
      destroy(stream, reason);
    },
    close() {
      if (closed !== undefined || stream.writableEnded) return undefined;
      closed = Promise.withResolvers();
      stream.end();
      return closed.promise;
    },
  }, { highWaterMark: stream.writableHighWaterMark });
}

function readableToWeb(stream, options = {}) {
  if (typeof stream?._readableState !== 'object') {
    throw invalidArgumentType('streamReadable', 'an stream.Readable', stream);
  }
  if (!canRead(stream)) {
    const cancelled = new ReadableStream();
    cancelled.cancel();
    return cancelled;
  }
  const { readableObjectMode: isObjectMode, readableHighWaterMark: highWaterMark } = stream;
  const size = isObjectMode ? undefined : (chunk) => chunk.byteLength;
  let controller;
  let isCancelled = false;
  stream.pause();
  const forget = finished(stream, (failure) => {
    const error = reasonFor(failure);
    forget();
    stream.on('error', nop);
    if (error) controller.error(error);
    else if (!isCancelled) controller.close();
  });
  stream.on('data', (chunk) => {
    controller.enqueue(Buffer.isBuffer(chunk) && !isObjectMode ? new Uint8Array(chunk) : chunk);
    if (controller.desiredSize <= 0) stream.pause();
  });
  return new ReadableStream({
    start(own) {
      controller = own;
    },
    pull() {
      stream.resume();
    },
    cancel(reason) {
      isCancelled = true;
      destroy(stream, reason);
    },
  }, options?.strategy || { highWaterMark, size });
}

function duplexToWeb(duplex) {
  if (typeof duplex?._writableState !== 'object' || typeof duplex._readableState !== 'object') {
    throw invalidArgumentType('duplex', 'an stream.Duplex', duplex);
  }
  return { writable: writableToWeb(duplex), readable: readableToWeb(duplex) };
}

/** Calls back outside the promise's job, so what it throws isn't a rejection. */
function calling(callback, stream) {
  return (error) => {
    try {
      callback(error);
    } catch (reason) {
      process.nextTick(() => {
        if (stream === undefined) throw reason;
        destroy(stream, reason);
      });
    }
  };
}

/** The methods that write to a web stream, for one of Node's that `streamOf` gives. */
function writingTo(writer, state, streamOf, areStringsDecoded) {
  return {
    writev(chunks, callback) {
      const done = calling(callback, streamOf());
      writer.ready
        .then(() => Promise.all(chunks.map(({ chunk }) => writer.write(chunk))))
        .then(() => done(), done);
    },
    write(chunk, encoding, callback) {
      let data = chunk;
      if (typeof chunk === 'string' && areStringsDecoded) {
        data = new Uint8Array(Buffer.from(chunk, encoding));
      }
      const done = calling(callback, streamOf());
      writer.ready.then(() => writer.write(data)).then(() => done(), done);
    },
    final(callback) {
      if (state.isClosed) return;
      const done = calling(callback, streamOf());
      writer.close().then(() => done(), done);
    },
  };
}

function readingFrom(reader, streamOf) {
  return () => {
    reader.read().then(
      ({ value, done }) => streamOf().push(done ? null : value),
      (error) => destroy(streamOf(), error),
    );
  };
}

function checkEncoding(encoding) {
  if (encoding !== undefined && !Buffer.isEncoding(encoding)) {
    throw invalidArgumentValue(`${encoding}`, 'options.encoding');
  }
}

function writableFromWeb(web, options = {}) {
  if (!isWritableStream(web)) {
    throw invalidArgumentType('writableStream', 'an instance of WritableStream', web);
  }
  checkObject(options, 'options');
  const { highWaterMark, decodeStrings = true, objectMode = false, signal } = options;
  checkBoolean(objectMode, 'options.objectMode');
  checkBoolean(decodeStrings, 'options.decodeStrings');
  const writer = web.getWriter();
  const state = { isClosed: false };
  const writable = new Writable({
    highWaterMark,
    objectMode,
    decodeStrings,
    signal,
    ...writingTo(writer, state, () => writable, decodeStrings && !objectMode),
    destroy(error, callback) {
      const done = () => calling(callback)(error);
      if (state.isClosed) done();
      else (error == null ? writer.close() : writer.abort(error)).then(done, done);
    },
  });
  writer.closed.then(
    () => {
      state.isClosed = true;
      if (!writable.writableEnded) destroy(writable, prematureClose());
    },
    (error) => {
      state.isClosed = true;
      destroy(writable, error);
    },
  );
  return writable;
}

function readableFromWeb(web, options = {}) {
  if (!isReadableStream(web)) {
    throw invalidArgumentType('readableStream', 'an instance of ReadableStream', web);
  }
  checkObject(options, 'options');
  const { highWaterMark, encoding, objectMode = false, signal } = options;
  checkEncoding(encoding);
  checkBoolean(objectMode, 'options.objectMode');
  const reader = web.getReader();
  let isClosed = false;
  const readable = new Readable({
    objectMode,
    highWaterMark,
    encoding,
    signal,
    read: readingFrom(reader, () => readable),
    destroy(error, callback) {
      const done = () => calling(callback)(error);
      if (isClosed) done();
      else reader.cancel(error).then(done, done);
    },
  });
  reader.closed.then(
    () => {
      isClosed = true;
    },
    (error) => {
      isClosed = true;
      destroy(readable, error);
    },
  );
  return readable;
}

function duplexFromWeb(pair = {}, options = {}) {
  checkObject(pair, 'pair');
  if (!isReadableStream(pair.readable)) {
    throw invalidArgumentType('pair.readable', 'an instance of ReadableStream', pair.readable);
  }
  if (!isWritableStream(pair.writable)) {
    throw invalidArgumentType('pair.writable', 'an instance of WritableStream', pair.writable);
  }
  checkObject(options, 'options');
  const {
    allowHalfOpen = false, objectMode = false, encoding, decodeStrings = true, highWaterMark, signal,
  } = options;
  checkBoolean(objectMode, 'options.objectMode');
  checkEncoding(encoding);
  const writer = pair.writable.getWriter();
  const reader = pair.readable.getReader();
  const writing = { isClosed: false };
  const reading = { isClosed: false };
  const duplex = new Duplex({
    allowHalfOpen,
    highWaterMark,
    objectMode,
    encoding,
    decodeStrings,
    signal,
    ...writingTo(writer, writing, () => duplex, decodeStrings && !objectMode),
    read: readingFrom(reader, () => duplex),
    destroy(error, callback) {
      const done = () => calling(callback)(error);
      const closing = [];
      if (!writing.isClosed) closing.push(writer.abort(error));
      if (!reading.isClosed) closing.push(reader.cancel(error));
      if (closing.length === 0) done();
      else Promise.all(closing).then(done, done);
    },
  });
  const fail = (error) => {
    writing.isClosed = true;
    reading.isClosed = true;
    destroy(duplex, error);
  };
  writer.closed.then(() => {
    writing.isClosed = true;
    if (!duplex.writableEnded) destroy(duplex, prematureClose());
  }, fail);
  reader.closed.then(() => {
    reading.isClosed = true;
  }, fail);
  return duplex;
}

/** `finished` of a web stream. */
function finishedWeb(stream, { signal }, callback) {
  let isCalled = false;
  const call = (error) => {
    if (isCalled) return;
    isCalled = true;
    signal?.removeEventListener('abort', onAbort);
    callback.call(stream, error);
  };
  const onAbort = () => call(new AbortError(undefined, { cause: signal.reason }));
  if (signal?.aborted) process.nextTick(onAbort);
  else signal?.addEventListener('abort', onAbort, { once: true });
  const whenClosed = isReadableStream(stream) ? whenReadableClosed : whenWritableClosed;
  whenClosed(stream).then(
    () => process.nextTick(call),
    (error) => process.nextTick(call, error),
  );
  return nop;
}

/** Writes what an iterable has to a web stream. */
async function pumpToWeb(iterable, stream, doesEnd, callback) {
  const writer = (isTransformStream(stream) ? stream.writable : stream).getWriter();
  try {
    for await (const chunk of iterable) {
      await writer.ready;
      writer.write(chunk).catch(nop);
    }
    await writer.ready;
    if (doesEnd) await writer.close();
    callback();
  } catch (error) {
    try {
      await writer.abort(error);
      callback(error);
    } catch (reason) {
      callback(reason);
    }
  }
}

/** Lets one of Node's streams write to a web stream, as `compose` needs it. */
function writesToWeb(stream, web) {
  const writer = (isTransformStream(web) ? web.writable : web).getWriter();
  let onFinish = null;
  stream._write = (chunk, encoding, callback) => {
    writer.ready.then(() => {
      writer.write(chunk).catch(nop);
      callback();
    }).catch(callback);
  };
  stream._final = (callback) => {
    writer.ready.then(() => {
      writer.close().catch(nop);
      onFinish = callback;
    }).catch(callback);
  };
  return {
    end() {
      const callback = onFinish;
      onFinish = null;
      callback?.();
    },
    forget() {
      onFinish = null;
    },
  };
}

/** Lets one of Node's streams read what a web stream has, as `compose` needs it. */
function readsFromWeb(stream, web) {
  const reader = (isTransformStream(web) ? web.readable : web).getReader();
  stream._read = async () => {
    try {
      while (true) {
        const { value, done } = await reader.read();
        if (done) {
          stream.push(null);
          return;
        }
        if (!stream.push(value)) return;
      }
    } catch {
      // The pipeline destroys the stream.
    }
  };
}

provide('streams/web', {
  duplexFromWeb,
  duplexToWeb,
  finished: finishedWeb,
  isPair,
  isReadableStream,
  isTransformStream,
  isWebStream: (value) => isReadableStream(value) || isWritableStream(value) || isTransformStream(value),
  isWritableStream,
  pumpToWeb,
  readableFromWeb,
  readableToWeb,
  readsFromWeb,
  writableFromWeb,
  writableToWeb,
  writesToWeb,
});
