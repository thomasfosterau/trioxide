// What `node:http`'s requests and responses share, on either side.

import { _startReading } from 'internal/net';
import { Readable, Stream, finished } from 'stream';
import { codedError, invalidArgumentType, invalidArgumentValue } from 'internal/errors';
import { date, is_header, is_header_value, is_token, join_headers } from 'native:http';

export const nop = () => {};

export function inherit(constructor, parent, members) {
  Object.setPrototypeOf(constructor.prototype, parent.prototype);
  Object.setPrototypeOf(constructor, parent);
  Object.defineProperties(constructor.prototype, Object.getOwnPropertyDescriptors(members));
}

export const connectionReset = (message) => {
  const error = new Error(message);
  error.code = 'ECONNRESET';
  return error;
};

// Requests

/** Headers of which only the first counts. The values of others are joined. */
const FIRST_ONLY = new Set([
  'age', 'authorization', 'content-length', 'content-type', 'etag', 'expires', 'from', 'host',
  'if-modified-since', 'if-unmodified-since', 'last-modified', 'location', 'max-forwards',
  'proxy-authorization', 'referer', 'retry-after', 'server', 'user-agent',
]);

function joined(raw, joinDuplicates) {
  const headers = {};
  for (let i = 0; i < raw.length; i += 2) {
    const name = raw[i].toLowerCase();
    const value = raw[i + 1];
    const existing = headers[name];
    if (name === 'set-cookie') {
      if (existing === undefined) headers[name] = [value];
      else existing.push(value);
    } else if (typeof existing !== 'string') headers[name] = value;
    else if (name === 'cookie') headers[name] = `${existing}; ${value}`;
    else if (joinDuplicates || !FIRST_ONLY.has(name)) headers[name] = `${existing}, ${value}`;
  }
  return headers;
}

function distinct(raw) {
  const headers = { __proto__: null };
  for (let i = 0; i < raw.length; i += 2) {
    const name = raw[i].toLowerCase();
    (headers[name] ??= []).push(raw[i + 1]);
  }
  return headers;
}

const kHeaders = Symbol('kHeaders');
const kTrailers = Symbol('kTrailers');

export function IncomingMessage(socket) {
  Readable.call(this, socket ? { highWaterMark: socket.readableHighWaterMark } : undefined);
  this._readableState.readingMore = true;
  this.socket = socket;
  this.httpVersionMajor = null;
  this.httpVersionMinor = null;
  this.httpVersion = null;
  this.complete = false;
  this[kHeaders] = null;
  this.rawHeaders = [];
  this[kTrailers] = null;
  this.rawTrailers = [];
  this.joinDuplicateHeaders = false;
  this.aborted = false;
  this.upgrade = null;
  this.url = '';
  this.method = null;
  this.statusCode = null;
  this.statusMessage = null;
  this._isConsumed = false;
}
inherit(IncomingMessage, Readable, {
  get connection() {
    return this.socket;
  },
  set connection(value) {
    this.socket = value;
  },
  get headers() {
    this[kHeaders] ??= joined(this.rawHeaders, this.joinDuplicateHeaders);
    return this[kHeaders];
  },
  set headers(value) {
    this[kHeaders] = value;
  },
  get headersDistinct() {
    return distinct(this.rawHeaders);
  },
  get trailers() {
    this[kTrailers] ??= joined(this.rawTrailers, this.joinDuplicateHeaders);
    return this[kTrailers];
  },
  set trailers(value) {
    this[kTrailers] = value;
  },
  get trailersDistinct() {
    return distinct(this.rawTrailers);
  },
  setTimeout(delay, callback) {
    if (callback) this.on('timeout', callback);
    this.socket.setTimeout(delay);
    return this;
  },
  _read() {
    if (!this._isConsumed) {
      this._readableState.readingMore = false;
      this._isConsumed = true;
    }
    if (this.socket.readable) _startReading(this.socket);
  },
  _destroy(error, callback) {
    if (!this.readableEnded || !this.complete) {
      this.aborted = true;
      this.emit('aborted');
    }
    // Nobody has to listen for a client that leaves.
    const done = (reason) => callback(this.listenerCount('error') > 0 ? reason : null);
    if (this.socket && !this.socket.destroyed && this.aborted) {
      this.socket.destroy(error);
      const forget = finished(this.socket, (reason) => {
        forget();
        const isExpected = reason?.code === 'ERR_STREAM_PREMATURE_CLOSE';
        process.nextTick(done, (isExpected ? null : reason) || error);
      });
    } else process.nextTick(done, error);
  },
  /** Drops the rest of the body. */
  _dump() {
    if (this._isDumped) return;
    this._isDumped = true;
    this.resume();
  },
});

// Responses

export function validateHeaderName(name, label = 'Header name') {
  if (typeof name !== 'string' || !name || !is_token(name)) {
    throw codedError(TypeError, 'ERR_INVALID_HTTP_TOKEN', `${label} must be a valid HTTP token ["${name}"]`);
  }
}

export function validateHeaderValue(name, value) {
  if (value === undefined) {
    throw codedError(
      TypeError,
      'ERR_HTTP_INVALID_HEADER_VALUE',
      `Invalid value "${value}" for header "${name}"`,
    );
  }
  if (!is_header_value(`${value}`)) {
    throw codedError(TypeError, 'ERR_INVALID_CHAR', `Invalid character in header content ["${name}"]`);
  }
}

export const headersSent = (action) =>
  codedError(
    Error,
    'ERR_HTTP_HEADERS_SENT',
    `Cannot ${action} headers after they are sent to the client`,
  );

const hasClose = (value) => /(?:^|\W)close(?:$|\W)/i.test(value);
export const hasChunked = (value) => /(?:^|\W)chunked(?:$|\W)/i.test(value);
export const hasContinue = (value) => /(?:^|\W)100-continue(?:$|\W)/i.test(value);

/** What a message keeps for itself. */
export class OutgoingState {
  /** What waits for the socket: data, encodings and callbacks in turn. */
  waiting = [];
  headers = null;
  isLast = false;
  usesDefaultKeepAlive = true;
  isConnectionRemoved = false;
  isLengthRemoved = false;
  isCodingRemoved = false;
  bytesWritten = 0;
  contentLength = null;
  hasBody = true;
  trailer = '';
  isHeadSent = false;
  corked = 0;
  isClosed = false;
  needsDrain = false;
  expectsContinue = false;
  isContinueSent = false;
  errored = null;
  keepAliveTimeout = 0;
  maxRequestsPerSocket = 0;
  /** What a server's response is for. */
  connection = null;

  constructor(highWaterMark) {
    this.highWaterMark = Number(highWaterMark);
  }
}

export function OutgoingMessage(options) {
  Stream.call(this);
  this._state = new OutgoingState(options?.highWaterMark ?? 64 * 1024);
  this.outputSize = 0;
  this.writable = true;
  this.destroyed = false;
  this.chunkedEncoding = false;
  this.shouldKeepAlive = true;
  this.maxRequestsOnConnectionReached = false;
  this.useChunkedEncodingByDefault = true;
  this.sendDate = false;
  this.strictContentLength = false;
  this.finished = false;
  this.socket = null;
  this._header = null;
}

/** A head being written, and what its headers say of the framing. */
class Head {
  hasConnection = false;
  hasCoding = false;
  hasLength = false;
  hasDate = false;
  hasExpect = false;
  hasTrailer = false;

  constructor(firstLine) {
    this.text = String(firstLine);
  }
}

/** Adds one header to a head being written, and notes what it means for the framing. */
function storeHeader(message, head: Head, name, value, isValidated) {
  const state: OutgoingState = message._state;
  if (!isValidated) validateHeaderName(name);
  if (Array.isArray(value)) {
    if (name.toLowerCase() === 'cookie' && value.length > 1) {
      storeHeader(message, head, name, value.join('; '), isValidated);
    } else for (const own of value) storeHeader(message, head, name, own, isValidated);
    return;
  }
  if (!isValidated) validateHeaderValue(name, value);
  head.text += `${name}: ${value}\r\n`;
  switch (name.toLowerCase()) {
    case 'connection':
      head.hasConnection = true;
      state.isConnectionRemoved = false;
      if (hasClose(value)) state.isLast = true;
      else message.shouldKeepAlive = true;
      break;
    case 'transfer-encoding':
      head.hasCoding = true;
      state.isCodingRemoved = false;
      if (hasChunked(value)) message.chunkedEncoding = true;
      break;
    case 'content-length':
      head.hasLength = true;
      state.contentLength = +value;
      state.isLengthRemoved = false;
      break;
    case 'date':
      head.hasDate = true;
      break;
    case 'expect':
      head.hasExpect = true;
      break;
    case 'trailer':
      head.hasTrailer = true;
      break;
    case 'keep-alive':
      state.usesDefaultKeepAlive = false;
      break;
  }
}

/** Writes the head: its first line, the program's headers and the ones left to `node:http`. */
export function storeHead(message, firstLine, headers) {
  const state: OutgoingState = message._state;
  const head = new Head(firstLine);
  if (headers) {
    const lines = headers === state.headers ? join_headers(headers) : undefined;
    if (lines !== undefined) {
      head.text += lines;
      head.hasDate = headers.date !== undefined;
      const length = headers['content-length'];
      if (length !== undefined) {
        head.hasLength = true;
        state.contentLength = +length[1];
        state.isLengthRemoved = false;
      }
    } else if (headers === state.headers) {
      for (const key in headers) {
        const [name, value] = headers[key];
        storeHeader(message, head, name, value, true);
      }
    } else if (Array.isArray(headers)) {
      if (headers.length > 0 && Array.isArray(headers[0])) {
        for (const [name, value] of headers) storeHeader(message, head, name, value, false);
      } else {
        if (headers.length % 2 !== 0) throw invalidArgumentValue('headers', headers);
        for (let i = 0; i < headers.length; i += 2) {
          storeHeader(message, head, headers[i], headers[i + 1], false);
        }
      }
    } else {
      for (const name in headers) {
        if (Object.hasOwn(headers, name)) storeHeader(message, head, name, headers[name], false);
      }
    }
  }
  if (message.sendDate && !head.hasDate) head.text += `Date: ${date()}\r\n`;
  const { statusCode } = message;
  if (message.chunkedEncoding && (statusCode === 204 || statusCode === 304)) {
    message.chunkedEncoding = false;
    message.shouldKeepAlive = false;
  }
  if (state.isConnectionRemoved) state.isLast = !message.shouldKeepAlive;
  else if (!head.hasConnection) {
    const keepsAlive =
      message.shouldKeepAlive &&
      (head.hasLength || message.useChunkedEncodingByDefault || Boolean(message.agent));
    if (keepsAlive && message.maxRequestsOnConnectionReached) head.text += 'Connection: close\r\n';
    else if (keepsAlive) {
      head.text += 'Connection: keep-alive\r\n';
      if (state.keepAliveTimeout && state.usesDefaultKeepAlive) {
        const seconds = Math.floor(state.keepAliveTimeout / 1000);
        const most = state.maxRequestsPerSocket;
        const max = ~~most > 0 ? `, max=${most}` : '';
        head.text += `Keep-Alive: timeout=${seconds}${max}\r\n`;
      }
    } else {
      state.isLast = true;
      head.text += 'Connection: close\r\n';
    }
  }
  if (!head.hasLength && !head.hasCoding) {
    if (!state.hasBody) message.chunkedEncoding = false;
    else if (!message.useChunkedEncodingByDefault) state.isLast = true;
    else if (
      !head.hasTrailer &&
      !state.isLengthRemoved &&
      typeof state.contentLength === 'number'
    ) {
      head.text += `Content-Length: ${state.contentLength}\r\n`;
    } else if (!state.isCodingRemoved) {
      head.text += 'Transfer-Encoding: chunked\r\n';
      message.chunkedEncoding = true;
    } else state.isLast = true;
  }
  if (!message.chunkedEncoding && head.hasTrailer) {
    throw codedError(
      Error,
      'ERR_HTTP_TRAILER_INVALID',
      'Trailers are invalid with this transfer encoding',
    );
  }
  message._header = `${head.text}\r\n`;
  state.isHeadSent = false;
  if (head.hasExpect) message._send('');
}

const byteLength = (chunk, encoding) =>
  typeof chunk === 'string' ? Buffer.byteLength(chunk, encoding) : chunk.byteLength;

const lengthMismatch = (written, expected) =>
  codedError(
    Error,
    'ERR_HTTP_CONTENT_LENGTH_MISMATCH',
    `Response body's content-length of ${written} byte(s) does not match the content-length of ${expected} byte(s) set in header`,
  );

function uncorkLater(socket) {
  socket.uncork();
}

function failWrite(message, error, callback) {
  process.nextTick(() => {
    callback(error);
    message.emit('error', error);
  });
}

function writeBody(message, chunk, encoding, callback, isEnd) {
  const state: OutgoingState = message._state;
  if (chunk === null) {
    throw codedError(TypeError, 'ERR_STREAM_NULL_VALUES', 'May not write null values to stream');
  }
  if (typeof chunk !== 'string' && !(chunk instanceof Uint8Array)) {
    throw invalidArgumentType(
      'chunk',
      'of type string or an instance of Buffer or Uint8Array',
      chunk,
    );
  }
  const done = typeof callback === 'function' ? callback : nop;
  if (message.finished) {
    failWrite(message, codedError(Error, 'ERR_STREAM_WRITE_AFTER_END', 'write after end'), done);
    return false;
  }
  if (message.destroyed) {
    const text = 'Cannot call write after a stream was destroyed';
    process.nextTick(done, codedError(Error, 'ERR_STREAM_DESTROYED', text));
    return false;
  }
  const length = Number(byteLength(chunk, encoding));
  if (message.strictContentLength) {
    state.bytesWritten += length;
    const expected = state.contentLength;
    const isWrong = isEnd ? state.bytesWritten !== expected : state.bytesWritten > expected;
    if (expected != null && isWrong && !state.isLengthRemoved && state.hasBody) {
      throw lengthMismatch(state.bytesWritten, expected);
    }
  }
  if (!message._header) {
    if (isEnd) state.contentLength ??= length;
    message._implicitHeader();
  }
  if (!state.hasBody) {
    process.nextTick(done);
    return true;
  }
  const { socket } = message;
  if (!isEnd && socket && !socket.writableCorked) {
    socket.cork();
    process.nextTick(uncorkLater, socket);
  }
  if (message.chunkedEncoding && length !== 0) {
    message._send(`${length.toString(16)}\r\n`, 'latin1', null);
    message._send(chunk, encoding, null);
    return message._send('\r\n', null, done);
  }
  return message._send(chunk, encoding, done);
}

function setOut(message, name, value) {
  const state: OutgoingState = message._state;
  (state.headers ??= { __proto__: null })[name.toLowerCase()] = [name, value];
}

inherit(OutgoingMessage, Stream, {
  // Some packages use these of Node's.
  get _contentLength() {
    return this._state.contentLength;
  },
  set _contentLength(value) {
    this._state.contentLength = value;
  },
  get _hasBody() {
    return this._state.hasBody;
  },
  set _hasBody(value) {
    this._state.hasBody = Boolean(value);
  },
  get connection() {
    return this.socket;
  },
  set connection(value) {
    this.socket = value;
  },
  get headersSent() {
    return Boolean(this._header);
  },
  get errored() {
    return this._state.errored ?? null;
  },
  get closed() {
    return this._state.isClosed;
  },
  get writableEnded() {
    return this.finished;
  },
  get writableFinished() {
    return (
      this.finished &&
      this.outputSize === 0 &&
      (!this.socket || this.socket.writableLength === 0)
    );
  },
  get writableObjectMode() {
    return false;
  },
  get writableLength() {
    return this.outputSize + (this.socket ? this.socket.writableLength : 0);
  },
  get writableHighWaterMark() {
    return this.socket ? this.socket.writableHighWaterMark : this._state.highWaterMark;
  },
  get writableCorked() {
    return this.socket ? this.socket.writableCorked : this._state.corked;
  },
  get writableNeedDrain() {
    return !this.destroyed && !this.finished && Boolean(this._state.needsDrain);
  },
  cork() {
    const state: OutgoingState = this._state;
    state.corked++;
    this.socket?.cork();
  },
  uncork() {
    const state: OutgoingState = this._state;
    state.corked--;
    this.socket?.uncork();
  },
  setTimeout(delay, callback) {
    if (callback) this.on('timeout', callback);
    if (this.socket) this.socket.setTimeout(delay);
    else this.once('socket', (socket) => socket.setTimeout(delay));
    return this;
  },
  destroy(error) {
    if (this.destroyed) return this;
    this.destroyed = true;
    this._state.errored = error;
    if (this.socket) this.socket.destroy(error);
    else this.once('socket', (socket) => socket.destroy(error));
    return this;
  },
  setHeader(name, value) {
    if (this._header) throw headersSent('set');
    if (!is_header(name, value)) {
      validateHeaderName(name);
      validateHeaderValue(name, value);
    }
    setOut(this, name, value);
    return this;
  },
  setHeaders(headers) {
    if (this._header) throw headersSent('set');
    if (typeof headers?.keys !== 'function' || Array.isArray(headers)) {
      throw invalidArgumentType('headers', 'an instance of Headers or Map', headers);
    }
    for (const [name, value] of headers) this.setHeader(name, value);
    return this;
  },
  appendHeader(name, value) {
    if (this._header) throw headersSent('append');
    validateHeaderName(name);
    validateHeaderValue(name, value);
    const existing = this._state.headers?.[name.toLowerCase()];
    if (existing === undefined) setOut(this, name, value);
    else existing[1] = [existing[1], value].flat();
    return this;
  },
  getHeader(name) {
    if (typeof name !== 'string') throw invalidArgumentType('name', 'of type string', name);
    return this._state.headers?.[name.toLowerCase()]?.[1];
  },
  getHeaderNames() {
    const state: OutgoingState = this._state;
    return state.headers === null ? [] : Object.keys(state.headers);
  },
  getRawHeaderNames() {
    const state: OutgoingState = this._state;
    return state.headers === null ? [] : Object.values(state.headers).map(([name]) => name);
  },
  getHeaders() {
    const state: OutgoingState = this._state;
    const headers = { __proto__: null };
    for (const key in state.headers) headers[key] = state.headers[key][1];
    return headers;
  },
  hasHeader(name) {
    if (typeof name !== 'string') throw invalidArgumentType('name', 'of type string', name);
    return Boolean(this._state.headers?.[name.toLowerCase()]);
  },
  removeHeader(name) {
    const state: OutgoingState = this._state;
    if (typeof name !== 'string') throw invalidArgumentType('name', 'of type string', name);
    if (this._header) throw headersSent('remove');
    const key = name.toLowerCase();
    if (key === 'connection') state.isConnectionRemoved = true;
    else if (key === 'content-length') state.isLengthRemoved = true;
    else if (key === 'transfer-encoding') state.isCodingRemoved = true;
    else if (key === 'date') this.sendDate = false;
    if (state.headers !== null) delete state.headers[key];
  },
  flushHeaders() {
    if (!this._header) this._implicitHeader();
    this._send('');
  },
  addTrailers(headers) {
    const state: OutgoingState = this._state;
    state.trailer = '';
    const list = Array.isArray(headers) ? headers : Object.entries(headers);
    for (const [name, value] of list) {
      validateHeaderName(name, 'Trailer name');
      validateHeaderValue(name, value);
      state.trailer += `${name}: ${value}\r\n`;
    }
  },
  _implicitHeader() {
    throw codedError(
      Error,
      'ERR_METHOD_NOT_IMPLEMENTED',
      'The _implicitHeader() method is not implemented',
    );
  },
  write(chunk, encoding, callback) {
    let [own, done] = [encoding, callback];
    if (typeof own === 'function') [own, done] = [null, own];
    const hasRoom = writeBody(this, chunk, own, done, false);
    if (!hasRoom) this._state.needsDrain = true;
    return hasRoom;
  },
  end(chunk, encoding, callback) {
    const state: OutgoingState = this._state;
    let [data, own, done] = [chunk, encoding, callback];
    if (typeof data === 'function') [data, own, done] = [null, null, data];
    else if (typeof own === 'function') [own, done] = [null, own];
    const { socket } = this;
    if (data) {
      if (this.finished) {
        const error = codedError(Error, 'ERR_STREAM_WRITE_AFTER_END', 'write after end');
        failWrite(this, error, typeof done === 'function' ? done : nop);
        return this;
      }
      socket?.cork();
      writeBody(this, data, own, null, true);
    } else if (this.finished) {
      if (typeof done === 'function') {
        if (this.writableFinished) {
          const text = 'Cannot call end after a stream was finished';
          done(codedError(Error, 'ERR_STREAM_ALREADY_FINISHED', text));
        } else this.on('finish', done);
      }
      return this;
    } else if (!this._header) {
      socket?.cork();
      state.contentLength = 0;
      this._implicitHeader();
    } else socket?.cork();
    if (typeof done === 'function') this.once('finish', done);
    if (
      this.strictContentLength &&
      state.hasBody &&
      state.contentLength != null &&
      state.bytesWritten !== state.contentLength
    ) {
      throw lengthMismatch(state.bytesWritten, state.contentLength);
    }
    const finish = () => {
      if (!this.socket?._hadError) this.emit('finish');
    };
    if (state.hasBody && this.chunkedEncoding) this._send(`0\r\n${state.trailer}\r\n`, 'latin1', finish);
    else if (!state.isHeadSent || this.writableLength || data) this._send('', 'latin1', finish);
    else process.nextTick(finish);
    if (socket) {
      // Everything goes out at once.
      socket._writableState.corked = 1;
      socket.uncork();
    }
    state.corked = 0;
    this.finished = true;
    if (state.waiting.length === 0 && this.socket?._httpMessage === this) this._finish();
    return this;
  },
  _finish() {
    this.emit('prefinish');
  },
  _send(data, encoding, callback) {
    const state: OutgoingState = this._state;
    if (!state.isHeadSent) {
      const isText = typeof data === 'string';
      state.isHeadSent = true;
      if (isText && (encoding === 'utf8' || encoding === 'latin1' || !encoding)) {
        // As in Node, headers that aren't ASCII then have the encoding of the body.
        return this._writeRaw(this._header + data, encoding, callback);
      }
      this._writeRaw(this._header, 'latin1', null);
    }
    return this._writeRaw(data, encoding, callback);
  },
  _writeRaw(data, encoding, callback) {
    const state: OutgoingState = this._state;
    const { socket } = this;
    if (socket?.destroyed) return false;
    if (socket?._httpMessage === this && socket.writable) {
      return socket.write(data, encoding || undefined, callback || undefined);
    }
    state.waiting.push(data, encoding, callback);
    this.outputSize += data.length;
    return this.outputSize < state.highWaterMark;
  },
  /** Sends what waited for the socket. */
  _flush() {
    const state: OutgoingState = this._state;
    const { socket } = this;
    if (!socket?.writable) return;
    let hasRoom = true;
    if (state.waiting.length > 0) {
      const { waiting } = state;
      state.waiting = [];
      this.outputSize = 0;
      socket.cork();
      for (let i = 0; i < waiting.length; i += 3) {
        hasRoom = socket.write(waiting[i], waiting[i + 1] || undefined, waiting[i + 2] || undefined);
      }
      socket.uncork();
    }
    if (this.finished) this._finish();
    else if (hasRoom && state.needsDrain) {
      state.needsDrain = false;
      this.emit('drain');
    }
  },
  pipe() {
    this.emit('error', codedError(Error, 'ERR_STREAM_CANNOT_PIPE', 'Cannot pipe, not readable'));
  },
});

export function emitClose(message) {
  const state: OutgoingState = message._state;
  if (state.isClosed) return;
  message.destroyed = true;
  state.isClosed = true;
  message.emit('close');
}

/** The drain of a socket is the drain of the message that it takes. */
export function onDrain() {
  const message = this._httpMessage;
  if (!message || message.finished) return;
  const state: OutgoingState = message._state;
  if (state.needsDrain) {
    state.needsDrain = false;
    message.emit('drain');
  }
}
