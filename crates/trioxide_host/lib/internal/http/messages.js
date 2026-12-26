// What `node:http`'s requests and responses share, on either side.

import { _startReading } from 'net';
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

export const kHeadersOut = Symbol('kHeadersOut');
const kCork = Symbol('kCork');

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

export function OutgoingMessage(options) {
  Stream.call(this);
  // What waits for the socket: data, encodings and callbacks in turn.
  this._outputData = [];
  this.outputSize = 0;
  this.writable = true;
  this.destroyed = false;
  this._isLast = false;
  this.chunkedEncoding = false;
  this.shouldKeepAlive = true;
  this.maxRequestsOnConnectionReached = false;
  this._usesDefaultKeepAlive = true;
  this.useChunkedEncodingByDefault = true;
  this.sendDate = false;
  this._isConnectionRemoved = false;
  this._isLengthRemoved = false;
  this._isCodingRemoved = false;
  this.strictContentLength = false;
  this._bytesWritten = 0;
  this._contentLength = null;
  this._hasBody = true;
  this._trailer = '';
  this.finished = false;
  this._isHeadSent = false;
  this[kCork] = 0;
  this._closed = false;
  this.socket = null;
  this._header = null;
  this[kHeadersOut] = null;
  this._keepAliveTimeout = 0;
  this._highWaterMark = options?.highWaterMark ?? 64 * 1024;
}

/** Adds one header to a head being written, and notes what it means for the framing. */
function storeHeader(message, state, name, value, isValidated) {
  if (!isValidated) validateHeaderName(name);
  if (Array.isArray(value)) {
    if (name.toLowerCase() === 'cookie' && value.length > 1) {
      storeHeader(message, state, name, value.join('; '), isValidated);
    } else for (const own of value) storeHeader(message, state, name, own, isValidated);
    return;
  }
  if (!isValidated) validateHeaderValue(name, value);
  state.head += `${name}: ${value}\r\n`;
  switch (name.toLowerCase()) {
    case 'connection':
      state.hasConnection = true;
      message._isConnectionRemoved = false;
      if (hasClose(value)) message._isLast = true;
      else message.shouldKeepAlive = true;
      break;
    case 'transfer-encoding':
      state.hasCoding = true;
      message._isCodingRemoved = false;
      if (hasChunked(value)) message.chunkedEncoding = true;
      break;
    case 'content-length':
      state.hasLength = true;
      message._contentLength = +value;
      message._isLengthRemoved = false;
      break;
    case 'date':
      state.hasDate = true;
      break;
    case 'expect':
      state.hasExpect = true;
      break;
    case 'trailer':
      state.hasTrailer = true;
      break;
    case 'keep-alive':
      message._usesDefaultKeepAlive = false;
      break;
  }
}

/** Writes the head: its first line, the program's headers and the ones left to `node:http`. */
export function storeHead(message, firstLine, headers) {
  const state = {
    head: firstLine,
    hasConnection: false,
    hasCoding: false,
    hasLength: false,
    hasDate: false,
    hasExpect: false,
    hasTrailer: false,
  };
  if (headers) {
    const lines = headers === message[kHeadersOut] ? join_headers(headers) : undefined;
    if (lines !== undefined) {
      state.head += lines;
      state.hasDate = headers.date !== undefined;
      const length = headers['content-length'];
      if (length !== undefined) {
        state.hasLength = true;
        message._contentLength = +length[1];
        message._isLengthRemoved = false;
      }
    } else if (headers === message[kHeadersOut]) {
      for (const key in headers) {
        const [name, value] = headers[key];
        storeHeader(message, state, name, value, true);
      }
    } else if (Array.isArray(headers)) {
      if (headers.length > 0 && Array.isArray(headers[0])) {
        for (const [name, value] of headers) storeHeader(message, state, name, value, false);
      } else {
        if (headers.length % 2 !== 0) throw invalidArgumentValue('headers', headers);
        for (let i = 0; i < headers.length; i += 2) {
          storeHeader(message, state, headers[i], headers[i + 1], false);
        }
      }
    } else {
      for (const name in headers) {
        if (Object.hasOwn(headers, name)) storeHeader(message, state, name, headers[name], false);
      }
    }
  }
  if (message.sendDate && !state.hasDate) state.head += `Date: ${date()}\r\n`;
  const { statusCode } = message;
  if (message.chunkedEncoding && (statusCode === 204 || statusCode === 304)) {
    message.chunkedEncoding = false;
    message.shouldKeepAlive = false;
  }
  if (message._isConnectionRemoved) message._isLast = !message.shouldKeepAlive;
  else if (!state.hasConnection) {
    const keepsAlive =
      message.shouldKeepAlive &&
      (state.hasLength || message.useChunkedEncodingByDefault || Boolean(message.agent));
    if (keepsAlive && message.maxRequestsOnConnectionReached) state.head += 'Connection: close\r\n';
    else if (keepsAlive) {
      state.head += 'Connection: keep-alive\r\n';
      if (message._keepAliveTimeout && message._usesDefaultKeepAlive) {
        const seconds = Math.floor(message._keepAliveTimeout / 1000);
        const most = message._maxRequestsPerSocket;
        const max = ~~most > 0 ? `, max=${most}` : '';
        state.head += `Keep-Alive: timeout=${seconds}${max}\r\n`;
      }
    } else {
      message._isLast = true;
      state.head += 'Connection: close\r\n';
    }
  }
  if (!state.hasLength && !state.hasCoding) {
    if (!message._hasBody) message.chunkedEncoding = false;
    else if (!message.useChunkedEncodingByDefault) message._isLast = true;
    else if (
      !state.hasTrailer &&
      !message._isLengthRemoved &&
      typeof message._contentLength === 'number'
    ) {
      state.head += `Content-Length: ${message._contentLength}\r\n`;
    } else if (!message._isCodingRemoved) {
      state.head += 'Transfer-Encoding: chunked\r\n';
      message.chunkedEncoding = true;
    } else message._isLast = true;
  }
  if (!message.chunkedEncoding && state.hasTrailer) {
    throw codedError(
      Error,
      'ERR_HTTP_TRAILER_INVALID',
      'Trailers are invalid with this transfer encoding',
    );
  }
  message._header = `${state.head}\r\n`;
  message._isHeadSent = false;
  if (state.hasExpect) message._send('');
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
  const length = byteLength(chunk, encoding);
  if (message.strictContentLength) {
    message._bytesWritten += length;
    const expected = message._contentLength;
    const isWrong = isEnd ? message._bytesWritten !== expected : message._bytesWritten > expected;
    if (expected != null && isWrong && !message._isLengthRemoved && message._hasBody) {
      throw lengthMismatch(message._bytesWritten, expected);
    }
  }
  if (!message._header) {
    if (isEnd) message._contentLength ??= length;
    message._implicitHeader();
  }
  if (!message._hasBody) {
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
  (message[kHeadersOut] ??= { __proto__: null })[name.toLowerCase()] = [name, value];
}

inherit(OutgoingMessage, Stream, {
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
    return this._errored ?? null;
  },
  get closed() {
    return this._closed;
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
    return this.socket ? this.socket.writableHighWaterMark : this._highWaterMark;
  },
  get writableCorked() {
    return this.socket ? this.socket.writableCorked : this[kCork];
  },
  get writableNeedDrain() {
    return !this.destroyed && !this.finished && Boolean(this._needsDrain);
  },
  cork() {
    this[kCork]++;
    this.socket?.cork();
  },
  uncork() {
    this[kCork]--;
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
    this._errored = error;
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
    const existing = this[kHeadersOut]?.[name.toLowerCase()];
    if (existing === undefined) setOut(this, name, value);
    else existing[1] = [existing[1], value].flat();
    return this;
  },
  getHeader(name) {
    if (typeof name !== 'string') throw invalidArgumentType('name', 'of type string', name);
    return this[kHeadersOut]?.[name.toLowerCase()]?.[1];
  },
  getHeaderNames() {
    return this[kHeadersOut] === null ? [] : Object.keys(this[kHeadersOut]);
  },
  getRawHeaderNames() {
    return this[kHeadersOut] === null ? [] : Object.values(this[kHeadersOut]).map(([name]) => name);
  },
  getHeaders() {
    const headers = { __proto__: null };
    for (const key in this[kHeadersOut]) headers[key] = this[kHeadersOut][key][1];
    return headers;
  },
  hasHeader(name) {
    if (typeof name !== 'string') throw invalidArgumentType('name', 'of type string', name);
    return Boolean(this[kHeadersOut]?.[name.toLowerCase()]);
  },
  removeHeader(name) {
    if (typeof name !== 'string') throw invalidArgumentType('name', 'of type string', name);
    if (this._header) throw headersSent('remove');
    const key = name.toLowerCase();
    if (key === 'connection') this._isConnectionRemoved = true;
    else if (key === 'content-length') this._isLengthRemoved = true;
    else if (key === 'transfer-encoding') this._isCodingRemoved = true;
    else if (key === 'date') this.sendDate = false;
    if (this[kHeadersOut] !== null) delete this[kHeadersOut][key];
  },
  flushHeaders() {
    if (!this._header) this._implicitHeader();
    this._send('');
  },
  addTrailers(headers) {
    this._trailer = '';
    const list = Array.isArray(headers) ? headers : Object.entries(headers);
    for (const [name, value] of list) {
      validateHeaderName(name, 'Trailer name');
      validateHeaderValue(name, value);
      this._trailer += `${name}: ${value}\r\n`;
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
    if (!hasRoom) this._needsDrain = true;
    return hasRoom;
  },
  end(chunk, encoding, callback) {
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
      this._contentLength = 0;
      this._implicitHeader();
    } else socket?.cork();
    if (typeof done === 'function') this.once('finish', done);
    if (
      this.strictContentLength &&
      this._hasBody &&
      this._contentLength != null &&
      this._bytesWritten !== this._contentLength
    ) {
      throw lengthMismatch(this._bytesWritten, this._contentLength);
    }
    const finish = () => {
      if (!this.socket?._hadError) this.emit('finish');
    };
    if (this._hasBody && this.chunkedEncoding) this._send(`0\r\n${this._trailer}\r\n`, 'latin1', finish);
    else if (!this._isHeadSent || this.writableLength || data) this._send('', 'latin1', finish);
    else process.nextTick(finish);
    if (socket) {
      // Everything goes out at once.
      socket._writableState.corked = 1;
      socket.uncork();
    }
    this[kCork] = 0;
    this.finished = true;
    if (this._outputData.length === 0 && this.socket?._httpMessage === this) this._finish();
    return this;
  },
  _finish() {
    this.emit('prefinish');
  },
  _send(data, encoding, callback) {
    if (!this._isHeadSent) {
      const isText = typeof data === 'string';
      this._isHeadSent = true;
      if (isText && (encoding === 'utf8' || encoding === 'latin1' || !encoding)) {
        // As in Node, headers that aren't ASCII then have the encoding of the body.
        return this._writeRaw(this._header + data, encoding, callback);
      }
      this._writeRaw(this._header, 'latin1', null);
    }
    return this._writeRaw(data, encoding, callback);
  },
  _writeRaw(data, encoding, callback) {
    const { socket } = this;
    if (socket?.destroyed) return false;
    if (socket?._httpMessage === this && socket.writable) {
      return socket.write(data, encoding || undefined, callback || undefined);
    }
    this._outputData.push(data, encoding, callback);
    this.outputSize += data.length;
    return this.outputSize < this._highWaterMark;
  },
  /** Sends what waited for the socket. */
  _flush() {
    const { socket } = this;
    if (!socket?.writable) return;
    const waiting = this._outputData.splice(0);
    this.outputSize = 0;
    socket.cork();
    let hasRoom = true;
    for (let i = 0; i < waiting.length; i += 3) {
      hasRoom = socket.write(waiting[i], waiting[i + 1] || undefined, waiting[i + 2] || undefined);
    }
    socket.uncork();
    if (this.finished) this._finish();
    else if (hasRoom && this._needsDrain) {
      this._needsDrain = false;
      this.emit('drain');
    }
  },
  pipe() {
    this.emit('error', codedError(Error, 'ERR_STREAM_CANNOT_PIPE', 'Cannot pipe, not readable'));
  },
});

export function emitClose(message) {
  if (message._closed) return;
  message.destroyed = true;
  message._closed = true;
  message.emit('close');
}

/** The drain of a socket is the drain of the message that it takes. */
export function onDrain() {
  const message = this._httpMessage;
  if (message && !message.finished && message._needsDrain) {
    message._needsDrain = false;
    message.emit('drain');
  }
}
