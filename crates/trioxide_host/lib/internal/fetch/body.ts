// The bodies of requests and responses (Fetch Standard §2.2.4 and §5.3).

import { Blob, blobOf } from 'internal/blob';
import { FormData, isFormData, parseMultipart, toMultipart } from 'internal/fetch/formdata';
import { serializeType, typeOf } from 'internal/fetch/mime';
import { failure, toDOMString, toUSVString } from 'internal/fetch/webidl';
import { close, enqueue, respondToClose } from 'internal/streams/bytes';
import { ReadableRecord } from 'internal/streams/common';
import { ReadableStream, createReadableBytes, readableOf } from 'internal/streams/readable';

const encode = (text) => new TextEncoder().encode(text);

/** "A body". Without a `source` it can only be read once. */
export class Body {
  constructor(stream, source = null, length = null) {
    this.stream = stream;
    this.source = source;
    this.length = length;
  }
}

/** Web IDL's `BodyInit`. */
export function toBodyInit(value, prefix, argument) {
  if (typeof value === 'string') return toUSVString(value);
  if (readableOf(value) !== undefined || value?.[Symbol.asyncIterator] || blobOf(value) !== undefined) return value;
  if (ArrayBuffer.isView(value) || value instanceof ArrayBuffer) {
    const buffer = ArrayBuffer.isView(value) ? value.buffer : value;
    if (buffer instanceof SharedArrayBuffer) throw failure('ArrayBuffer', 'SharedArrayBuffer is not allowed.');
    if (buffer.resizable) throw failure('ArrayBuffer', 'Received a resizable ArrayBuffer.');
    return value;
  }
  if (isFormData(value) || value instanceof URLSearchParams) return value;
  return toDOMString(value, prefix, argument);
}

/** `{ body, type }`: "extract" a body. `isReadOnce` says that nothing needs the source of bytes after the stream. */
export function extractBody(object, isKeptAlive = false, isReadOnce = false) {
  if (readableOf(object) !== undefined) {
    if (isKeptAlive) throw new TypeError('keepalive');
    checkUnused(object);
    return { body: new Body(object), type: null };
  }
  if (blobOf(object) !== undefined) {
    return { body: new Body(object.stream(), object, object.size), type: object.type || null };
  }
  if (isFormData(object)) {
    const { parts, type } = toMultipart(object);
    const length = parts.reduce((total, part) => total + (part.size ?? part.byteLength), 0);
    return { body: new Body(streamOf(readParts(parts)), object, length), type };
  }
  if (typeof object === 'string') return fromBytes(object, 'text/plain;charset=UTF-8');
  if (object instanceof URLSearchParams) {
    return fromBytes(object.toString(), 'application/x-www-form-urlencoded;charset=UTF-8');
  }
  if (object instanceof ArrayBuffer) return fromBytes(new Uint8Array(object.slice()), null, isReadOnce);
  if (ArrayBuffer.isView(object)) {
    return fromBytes(new Uint8Array(object.buffer, object.byteOffset, object.byteLength).slice(), null, isReadOnce);
  }
  if (isKeptAlive) throw new TypeError('keepalive');
  return { body: new Body(streamOf(object)), type: null };
}

function checkUnused(object) {
  const stream: ReadableRecord = readableOf(object);
  if (stream.isDisturbed || stream.reader !== undefined) {
    throw new TypeError('Response body object should not be disturbed or locked');
  }
}

function fromBytes(source, type, isReadOnce = false) {
  const bytes = typeof source === 'string' ? encode(source) : source;
  const length = bytes.byteLength;
  const stream = createReadableBytes(async () => {
    const { controller } = stream;
    if (length > 0) enqueue(controller, isReadOnce || typeof source === 'string' ? bytes : bytes.slice());
    queueMicrotask(() => endOf(stream));
  });
  return { body: new Body(stream.object, source, length), type };
}

/** Closes a stream, unless it was cancelled before. */
function endOf(stream: ReadableRecord) {
  if (stream.state !== 'readable') return;
  try {
    close(stream.controller);
  } catch {
    // A buffer that is only partly filled, which failed the stream.
    return;
  }
  respondToClose(stream.controller);
}

async function* readParts(parts) {
  for (const part of parts) {
    if (blobOf(part) === undefined) yield part;
    else yield* part.stream();
  }
}

/** The bytes that an asynchronous iterable gives, which can be text. */
function streamOf(iterable) {
  let iterator;
  return new ReadableStream({
    type: 'bytes',
    async start() {
      iterator = iterable[Symbol.asyncIterator]();
    },
    async pull(controller) {
      const { value, done } = await iterator.next();
      if (done) {
        queueMicrotask(() => {
          controller.close();
          controller.byobRequest?.respond(0);
        });
        return;
      }
      const bytes = typeof value === 'string' ? encode(value) : new Uint8Array(value);
      if (bytes.byteLength > 0) controller.enqueue(bytes);
    },
    async cancel() {
      await iterator.return();
    },
  });
}

export function cloneBody(body: Body) {
  const [first, second] = body.stream.tee();
  body.stream = first;
  return new Body(second, body.source, body.length);
}

/** Whether something has read from a body. */
export function isRead(body: Body | null) {
  if (body === null) return false;
  const stream: ReadableRecord = readableOf(body.stream);
  return stream.isDisturbed;
}

export function isUnusable(body: Body | null) {
  if (body === null) return false;
  const stream: ReadableRecord = readableOf(body.stream);
  return stream.reader !== undefined || stream.isDisturbed;
}

/** The members that Request and Response share. `stateOf` returns an object's `body` and
 * `headers`, or throws. */
export function defineBody(Class, stateOf) {
  const methods = {
    blob() {
      return consume(stateOf, this, (bytes, type) => {
        return new Blob([bytes], { type: type === undefined ? '' : serializeType(type) });
      });
    },
    arrayBuffer() {
      return consume(stateOf, this, (bytes) => bytes.buffer);
    },
    text() {
      return consume(stateOf, this, decode);
    },
    json() {
      return consume(stateOf, this, (bytes) => JSON.parse(decode(bytes)));
    },
    formData() {
      return consume(stateOf, this, toFormData);
    },
    bytes() {
      return consume(stateOf, this, (bytes) => bytes);
    },
  };
  Object.assign(Class.prototype, methods);
}

function decode(bytes) {
  return new TextDecoder().decode(bytes);
}

function toFormData(bytes, type) {
  if (type?.essence === 'multipart/form-data') {
    const form = parseMultipart(bytes, type.parameters.get('boundary'));
    if (form === undefined) throw new TypeError('Failed to parse body as FormData.');
    return form;
  }
  if (type?.essence === 'application/x-www-form-urlencoded') {
    const form = new FormData();
    for (const [name, value] of new URLSearchParams(decode(bytes))) form.append(name, value);
    return form;
  }
  throw new TypeError(
    'Content-Type was not one of "multipart/form-data" or "application/x-www-form-urlencoded".',
  );
}

async function consume(stateOf, object, convert) {
  const { body, headers } = stateOf(object);
  if (isUnusable(body)) throw new TypeError('Body is unusable: Body has already been read');
  const { promise, resolve, reject } = Promise.withResolvers();
  const finish = (bytes) => {
    try {
      resolve(convert(bytes, typeOf(headers)));
    } catch (error) {
      reject(error);
    }
  };
  if (body === null) {
    finish(new Uint8Array(0));
    return promise;
  }
  await readFully(body, finish, reject);
  return promise;
}

async function readFully(body: Body, finish, fail) {
  const reader = body.stream.getReader();
  try {
    finish(await readBytes(reader));
  } catch (error) {
    fail(error);
  }
}

export async function readBytes(reader) {
  const chunks = [];
  let length = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    if (!(value instanceof Uint8Array)) throw new TypeError('Received non-Uint8Array chunk');
    chunks.push(value);
    length += value.length;
  }
  const bytes = new Uint8Array(length);
  let at = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, at);
    at += chunk.length;
  }
  return bytes;
}
