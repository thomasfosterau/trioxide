// `Duplex.from` and `stream.compose` of node:stream, which make one stream of other things.

import { AbortError, codedError, invalidArgumentType, invalidArgumentValue, received } from 'internal/errors';
import { provide, provided } from 'internal/optional';
import { Duplex, Readable, finished, pipeline } from 'stream';

const isStream = (value) =>
  Boolean(value) && Boolean(
    value._readableState || value._writableState ||
    (typeof value.on === 'function' && (typeof value.write === 'function' || typeof value.pipe === 'function')),
  );

const isReadable = (value) =>
  typeof value?.pipe === 'function' && typeof value.on === 'function' &&
  (!value._writableState || (Boolean(value._readableState) && value._readableState.readable !== false));

const isWritable = (value) =>
  typeof value?.write === 'function' && typeof value.on === 'function' &&
  (!value._readableState || value._writableState?.writable !== false);

const isDuplex = (value) => Boolean(value?._readableState) && isStream(value) && typeof value.write === 'function';

const canRead = (stream) =>
  isReadable(stream) && !stream.destroyed && Boolean(stream.readable) && !stream._readableState?.endEmitted;

const canWrite = (stream) =>
  isWritable(stream) && !stream.destroyed && Boolean(stream.writable) && !stream.writableEnded;

const isBlob = (value) => typeof value?.arrayBuffer === 'function' && typeof value.stream === 'function';

const isIterable = (value) => Boolean(value?.[Symbol.asyncIterator] || value?.[Symbol.iterator]);

function destroy(stream, error) {
  if (!stream || stream.destroyed) return;
  stream.destroy?.(error || (canRead(stream) || canWrite(stream) ? new AbortError() : undefined));
}

/** Lets one of Node's streams read what another has. */
function readsFrom(stream, source) {
  let onReadable = null;
  source.on('readable', () => {
    const read = onReadable;
    onReadable = null;
    read?.();
  });
  source.on('end', () => stream.push(null));
  stream._read = () => {
    while (true) {
      const chunk = source.read();
      if (chunk === null) {
        onReadable = stream._read;
        return;
      }
      if (!stream.push(chunk)) return;
    }
  };
  return () => (onReadable = null);
}

/** Lets one of Node's streams write to another. `end` tells the first that the other finished. */
function writesTo(stream, target) {
  let onDrain = null;
  let onFinish = null;
  stream._write = (chunk, encoding, callback) => {
    if (target.write(chunk, encoding)) callback();
    else onDrain = callback;
  };
  stream._final = (callback) => {
    target.end();
    onFinish = callback;
  };
  target.on('drain', () => {
    const callback = onDrain;
    onDrain = null;
    callback?.();
  });
  return {
    end() {
      const callback = onFinish;
      onFinish = null;
      callback?.();
    },
    forget() {
      onDrain = null;
      onFinish = null;
    },
  };
}

/** One stream of a readable and a writable one. */
function join({ readable, writable }) {
  const source = readable && typeof readable.read !== 'function' ? Readable.wrap(readable) : readable;
  const reads = canRead(source);
  const writes = canWrite(writable);
  let onClose;
  const stream = new Duplex({
    readableObjectMode: Boolean(source?.readableObjectMode),
    writableObjectMode: Boolean(writable?.writableObjectMode),
    readable: reads,
    writable: writes,
  });
  const finish = (error) => {
    if (error) destroy(source, error);
    const callback = onClose;
    onClose = null;
    if (callback) callback(error);
    else if (error) stream.destroy(error);
  };
  let writing;
  let stopReading;
  if (writes) {
    finished(writable, finish);
    writing = writesTo(stream, writable);
    writable.on('finish', writing.end);
  }
  if (reads) {
    finished(source, finish);
    stopReading = readsFrom(stream, source);
  }
  stream._destroy = (given, callback) => {
    const error = given || (onClose === null ? given : new AbortError());
    writing?.forget();
    stopReading?.();
    if (onClose === null) {
      callback(error);
      return;
    }
    onClose = callback;
    destroy(writable, error);
    destroy(source, error);
  };
  return stream;
}

const invalidReturn = (expected, name, value) =>
  codedError(
    TypeError,
    'ERR_INVALID_RETURN_VALUE',
    `Expected ${expected} to be returned from the "${name}" function but got${received(value).replace(' Received', '')}.`,
  );

/** A function that takes what is written, as an iterable. */
function fromFunction(run, name) {
  let next = Promise.withResolvers();
  const controller = new AbortController();
  const { signal } = controller;
  async function* written() {
    while (true) {
      const { chunk, isLast, callback } = await next.promise;
      next = Promise.withResolvers();
      process.nextTick(callback);
      if (isLast) return;
      if (signal.aborted) throw new AbortError(undefined, { cause: signal.reason });
      yield chunk;
    }
  }
  // The next chunk is only written once this one's callback was called.
  const send = (item) => next.resolve(item);
  const value = run(written(), { signal });
  // It may be a class of streams.
  if (isDuplex(value)) return value;
  const options = {
    objectMode: true,
    write: (chunk, encoding, callback) => send({ chunk, isLast: false, callback }),
    final: (callback) => send({ isLast: true, callback }),
    destroy(error, callback) {
      controller.abort();
      callback(error);
    },
  };
  if (isIterable(value)) return fromIterable(value, options);
  if (typeof value?.then !== 'function') {
    throw invalidReturn('Iterable, AsyncIterable or AsyncFunction', name, value);
  }
  let stream;
  const result = value.then(
    (own) => {
      if (own != null) throw invalidReturn('nully', 'body', own);
    },
    (error) => destroy(stream, error),
  );
  stream = new Duplex({
    ...options,
    readable: false,
    final(callback) {
      options.final(() => {
        result.then(
          () => process.nextTick(callback, null),
          (error) => process.nextTick(callback, error),
        );
      });
    },
  });
  return stream;
}

function fromIterable(iterable, options) {
  const source = Readable.from(iterable, { objectMode: true });
  const stream = new Duplex({ objectMode: true, highWaterMark: 1, ...options });
  const stopReading = readsFrom(stream, source);
  source.on('error', (error) => stream.destroy(error));
  stream._destroy = (error, callback) => {
    stopReading();
    const end = () => {
      if (options.destroy) options.destroy(error, callback);
      else callback(error);
    };
    if (source.destroyed) end();
    else source.on('close', end).destroy(error);
  };
  return stream;
}

function fromPromise(promise) {
  const stream = new Duplex({ objectMode: true, writable: false, read() {} });
  promise.then(
    (value) => {
      if (value != null) stream.push(value);
      stream.push(null);
    },
    (error) => destroy(stream, error),
  );
  return stream;
}

function from(body, name = 'body') {
  const web = provided('streams/web');
  if (isDuplex(body)) return body;
  if (isReadable(body)) return join({ readable: body });
  if (isWritable(body)) return join({ writable: body });
  if (isStream(body)) return join({});
  if (web?.isReadableStream(body)) return join({ readable: web.readableFromWeb(body) });
  if (web?.isWritableStream(body)) return join({ writable: web.writableFromWeb(body) });
  if (typeof body === 'function') return fromFunction(body, name);
  if (isBlob(body)) return fromPromise(body.arrayBuffer());
  if (isIterable(body)) return fromIterable(body, { objectMode: true, writable: false });
  if (web?.isPair(body)) return web.duplexFromWeb(body);
  if (typeof body?.writable === 'object' || typeof body?.readable === 'object') {
    const { readable, writable } = body;
    return join({
      readable: readable ? (isReadable(readable) ? readable : from(readable)) : undefined,
      writable: writable ? (isWritable(writable) ? writable : from(writable)) : undefined,
    });
  }
  if (typeof body?.then === 'function') return fromPromise(body);
  throw invalidArgumentType(
    name,
    'of type function or an instance of Blob, ReadableStream, WritableStream, Stream, Iterable, AsyncIterable, ' +
      'or Promise or { readable, writable } pair',
    body,
  );
}

function compose(...given) {
  if (given.length === 0) throw codedError(TypeError, 'ERR_MISSING_ARGS', 'The "streams" argument must be specified');
  if (given.length === 1) return from(given[0]);
  const web = provided('streams/web');
  const last = given.length - 1;
  const streams = given.map((stream, i) =>
    typeof stream === 'function' && (i === 0 || i === last) ? from(stream) : stream);
  const reads = (stream) => canRead(stream) || Boolean(web?.isReadableStream(stream) || web?.isTransformStream(stream));
  const writes = (stream) => canWrite(stream) || Boolean(web?.isWritableStream(stream) || web?.isTransformStream(stream));
  streams.forEach((stream, i) => {
    if (!isStream(stream) && !web?.isWebStream(stream)) return;
    if (i < last && !reads(stream)) throw invalidArgumentValue(`streams[${i}]`, given[i], 'must be readable');
    if (i > 0 && !writes(stream)) throw invalidArgumentValue(`streams[${i}]`, given[i], 'must be writable');
  });

  let onClose;
  let stream;
  const [head] = streams;
  const tail = pipeline(streams, (error) => {
    const callback = onClose;
    onClose = null;
    if (callback) callback(error);
    else if (error) stream.destroy(error);
    else if (!isReading && !isWriting) stream.destroy();
  });
  const isWriting = writes(head);
  const isReading = reads(tail);
  stream = new Duplex({
    writableObjectMode: Boolean(head?.writableObjectMode),
    readableObjectMode: Boolean(tail?.readableObjectMode),
    writable: isWriting,
    readable: isReading,
  });
  let writing;
  let stopReading;
  if (isWriting) {
    writing = isStream(head) ? writesTo(stream, head) : web.writesToWeb(stream, head);
    finished(web?.isTransformStream(tail) ? tail.readable : tail, writing.end);
  }
  if (isReading) {
    if (isStream(tail)) stopReading = readsFrom(stream, tail);
    else web.readsFromWeb(stream, tail);
  }
  stream._destroy = (given, callback) => {
    const error = given || (onClose === null ? given : new AbortError());
    writing?.forget();
    stopReading?.();
    if (isStream(tail)) destroy(tail, error);
    if (onClose === null) callback(error);
    else onClose = callback;
  };
  return stream;
}

provide('streams/duplexify', { compose, from });
