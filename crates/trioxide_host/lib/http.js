// node:http: servers, their requests and responses. As in Node a connection's requests are
// answered in order, and a response is framed by what is known when its head is sent.

import { Server as NetServer, _startReading, _stopReading, kConsume } from 'net';
import { Readable, Stream, finished } from 'stream';
import {
  codedError,
  invalidArgumentType,
  invalidArgumentValue,
  outOfRange,
} from 'internal/errors';
import { date, is_header_value, is_token, parser as createParser } from 'native:http';

export const maxHeaderSize = 16 * 1024;

export const METHODS = [
  'ACL', 'BIND', 'CHECKOUT', 'CONNECT', 'COPY', 'DELETE', 'GET', 'HEAD', 'LINK', 'LOCK',
  'M-SEARCH', 'MERGE', 'MKACTIVITY', 'MKCALENDAR', 'MKCOL', 'MOVE', 'NOTIFY', 'OPTIONS', 'PATCH',
  'POST', 'PROPFIND', 'PROPPATCH', 'PURGE', 'PUT', 'QUERY', 'REBIND', 'REPORT', 'SEARCH',
  'SOURCE', 'SUBSCRIBE', 'TRACE', 'UNBIND', 'UNLINK', 'UNLOCK', 'UNSUBSCRIBE',
];

export const STATUS_CODES = {
  100: 'Continue',
  101: 'Switching Protocols',
  102: 'Processing',
  103: 'Early Hints',
  200: 'OK',
  201: 'Created',
  202: 'Accepted',
  203: 'Non-Authoritative Information',
  204: 'No Content',
  205: 'Reset Content',
  206: 'Partial Content',
  207: 'Multi-Status',
  208: 'Already Reported',
  226: 'IM Used',
  300: 'Multiple Choices',
  301: 'Moved Permanently',
  302: 'Found',
  303: 'See Other',
  304: 'Not Modified',
  305: 'Use Proxy',
  307: 'Temporary Redirect',
  308: 'Permanent Redirect',
  400: 'Bad Request',
  401: 'Unauthorized',
  402: 'Payment Required',
  403: 'Forbidden',
  404: 'Not Found',
  405: 'Method Not Allowed',
  406: 'Not Acceptable',
  407: 'Proxy Authentication Required',
  408: 'Request Timeout',
  409: 'Conflict',
  410: 'Gone',
  411: 'Length Required',
  412: 'Precondition Failed',
  413: 'Payload Too Large',
  414: 'URI Too Long',
  415: 'Unsupported Media Type',
  416: 'Range Not Satisfiable',
  417: 'Expectation Failed',
  418: "I'm a Teapot",
  421: 'Misdirected Request',
  422: 'Unprocessable Entity',
  423: 'Locked',
  424: 'Failed Dependency',
  425: 'Too Early',
  426: 'Upgrade Required',
  428: 'Precondition Required',
  429: 'Too Many Requests',
  431: 'Request Header Fields Too Large',
  451: 'Unavailable For Legal Reasons',
  500: 'Internal Server Error',
  501: 'Not Implemented',
  502: 'Bad Gateway',
  503: 'Service Unavailable',
  504: 'Gateway Timeout',
  505: 'HTTP Version Not Supported',
  506: 'Variant Also Negotiates',
  507: 'Insufficient Storage',
  508: 'Loop Detected',
  509: 'Bandwidth Limit Exceeded',
  510: 'Not Extended',
  511: 'Network Authentication Required',
};

const nop = () => {};

function inherit(constructor, parent, members) {
  Object.setPrototypeOf(constructor.prototype, parent.prototype);
  Object.setPrototypeOf(constructor, parent);
  Object.defineProperties(constructor.prototype, Object.getOwnPropertyDescriptors(members));
}

const connectionReset = (message) => {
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

const kHeadersOut = Symbol('kHeadersOut');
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

const headersSent = (action) =>
  codedError(
    Error,
    'ERR_HTTP_HEADERS_SENT',
    `Cannot ${action} headers after they are sent to the client`,
  );

const hasClose = (value) => /(?:^|\W)close(?:$|\W)/i.test(value);
const hasChunked = (value) => /(?:^|\W)chunked(?:$|\W)/i.test(value);
const hasContinue = (value) => /(?:^|\W)100-continue(?:$|\W)/i.test(value);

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
function storeHead(message, firstLine, headers) {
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
    if (headers === message[kHeadersOut]) {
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
      message.shouldKeepAlive && (state.hasLength || message.useChunkedEncodingByDefault);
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
    validateHeaderName(name);
    validateHeaderValue(name, value);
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
        // Header values are Latin-1, and nothing else in the head needs more than ASCII.
        if (/^[\x00-\x7f]*$/.test(this._header)) return this._writeRaw(this._header + data, encoding, callback);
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

export function ServerResponse(req, options) {
  OutgoingMessage.call(this, options);
  if (req.method === 'HEAD') this._hasBody = false;
  this.req = req;
  this.sendDate = true;
  this._isContinueSent = false;
  this._expectsContinue = false;
  if (req.httpVersionMajor < 1 || req.httpVersionMinor < 1) {
    this.useChunkedEncodingByDefault = hasChunked(req.headers.te ?? '');
    this.shouldKeepAlive = false;
  }
}

inherit(ServerResponse, OutgoingMessage, {
  statusCode: 200,
  statusMessage: undefined,
  assignSocket(socket) {
    if (socket._httpMessage) {
      throw codedError(
        Error,
        'ERR_HTTP_SOCKET_ASSIGNED',
        'ServerResponse has an already assigned socket',
      );
    }
    socket._httpMessage = this;
    this.socket = socket;
    this.emit('socket', socket);
    this._flush();
  },
  detachSocket(socket) {
    socket._httpMessage = null;
    this.socket = null;
  },
  writeContinue(callback) {
    this._writeRaw('HTTP/1.1 100 Continue\r\n\r\n', 'latin1', callback);
    this._isContinueSent = true;
  },
  writeProcessing(callback) {
    this._writeRaw('HTTP/1.1 102 Processing\r\n\r\n', 'latin1', callback);
  },
  writeEarlyHints(hints, callback) {
    if (hints === null || typeof hints !== 'object') {
      throw invalidArgumentType('hints', 'of type object', hints);
    }
    const links = [hints.link ?? []].flat();
    if (links.length === 0) return;
    let head = `HTTP/1.1 103 Early Hints\r\nLink: ${links.join(', ')}\r\n`;
    for (const name of Object.keys(hints)) {
      if (name === 'link') continue;
      validateHeaderName(name);
      validateHeaderValue(name, hints[name]);
      head += `${name}: ${hints[name]}\r\n`;
    }
    this._writeRaw(`${head}\r\n`, 'latin1', callback);
  },
  _implicitHeader() {
    this.writeHead(this.statusCode);
  },
  writeHead(statusCode, reason, headers) {
    if (this._header) throw headersSent('write');
    const code = statusCode | 0;
    if (code < 100 || code > 999) {
      throw codedError(
        RangeError,
        'ERR_HTTP_INVALID_STATUS_CODE',
        `Invalid status code: ${statusCode}`,
      );
    }
    let own = headers;
    if (typeof reason === 'string') this.statusMessage = reason;
    else {
      this.statusMessage ||= STATUS_CODES[code] || 'unknown';
      own ??= reason;
    }
    this.statusCode = code;
    let all = own;
    if (this[kHeadersOut] !== null) {
      // Headers set before give way to the ones here.
      if (Array.isArray(own)) {
        const pairs = Array.isArray(own[0]) ? own : null;
        if (!pairs && own.length % 2 !== 0) throw invalidArgumentValue('headers', own);
        const list = pairs ? pairs.flat(1) : own;
        for (let i = 0; i < list.length; i += 2) this.removeHeader(list[i]);
        for (let i = 0; i < list.length; i += 2) {
          if (list[i]) this.appendHeader(list[i], list[i + 1]);
        }
      } else if (own) {
        for (const name of Object.keys(own)) if (name) this.setHeader(name, own[name]);
      }
      all = this[kHeadersOut];
    }
    if (!is_header_value(this.statusMessage)) {
      throw codedError(TypeError, 'ERR_INVALID_CHAR', 'Invalid character in statusMessage');
    }
    if (code === 204 || code === 304 || (code >= 100 && code <= 199)) this._hasBody = false;
    if (this._expectsContinue && !this._isContinueSent) this.shouldKeepAlive = false;
    storeHead(this, `HTTP/1.1 ${code} ${this.statusMessage}\r\n`, all);
    return this;
  },
});
ServerResponse.prototype.writeHeader = ServerResponse.prototype.writeHead;

// Connections

/** What a parser reports, see `Event` in `trioxide_host::http`. */
const HEAD = 0;
const BODY = 1;
const END = 2;
const ERROR = 3;
const UPGRADE = 4;

/** One connection of a server: the requests on it and the responses that wait their turn. */
class Connection {
  incoming = null;
  requests = [];
  waiting = [];
  requestCount = 0;
  /** When the request being received started, for the server's timeouts. */
  startedAt = 0;
  isHeadComplete = false;
  isKeepAliveTimeoutSet = false;

  constructor(server, socket) {
    this.server = server;
    this.socket = socket;
    this.parse = createParser(server.maxHeaderSize);
    this.startedAt = performance.now();
    server._sockets.add(this);
    if (server.timeout) socket.setTimeout(server.timeout);
    socket.on('timeout', this.onTimeout);
    socket.on('error', this.onSocketError);
    socket.on('end', this.onEnd);
    socket.on('close', this.onClose);
    socket.on('drain', this.onDrain);
    socket[kConsume] = this.onData;
    socket._httpMessage = null;
    _startReading(socket);
  }

  /** Lets go of the socket. */
  detach() {
    const { socket } = this;
    socket.removeListener('timeout', this.onTimeout);
    socket.removeListener('error', this.onSocketError);
    socket.removeListener('end', this.onEnd);
    socket.removeListener('close', this.onClose);
    socket.removeListener('drain', this.onDrain);
    socket[kConsume] = null;
    this.server._sockets.delete(this);
    this.parse = null;
  }

  get isIdle() {
    return this.requests.length === 0 && this.socket._httpMessage === null && this.incoming === null;
  }

  onData = (chunk) => {
    const { server } = this;
    if (this.parse === null) return;
    const accepts = server.listenerCount('upgrade') > 0 || server.listenerCount('connect') > 0;
    this.handle(this.parse(chunk, accepts));
  };

  handle(events) {
    for (let i = 0; i < events.length; ) {
      switch (events[i]) {
        case HEAD:
          this.onHead(events, i);
          i += 7;
          break;
        case BODY:
          if (this.incoming !== null && !this.incoming._isDumped && !this.incoming.push(events[i + 1])) {
            _stopReading(this.socket);
          }
          i += 2;
          break;
        case END:
          this.onRequestEnd(events[i + 1]);
          i += 2;
          break;
        case ERROR: {
          const error = new Error(`Parse Error: ${events[i + 2]}`);
          error.code = events[i + 1];
          error.reason = events[i + 2];
          error.rawPacket = events[i + 3];
          this.fail(error);
          return;
        }
        case UPGRADE:
          this.onUpgrade(events[i + 1]);
          return;
      }
      if (this.socket.destroyed) return;
    }
  }

  onHead(events, at) {
    const { server, socket } = this;
    const [method, url, minor, rawHeaders, keepsAlive, isUpgrade] = events.slice(at + 1, at + 7);
    this.isHeadComplete = true;
    if (this.isKeepAliveTimeoutSet) {
      this.isKeepAliveTimeoutSet = false;
      socket.setTimeout(server.timeout || 0);
    }
    const req = new server._IncomingMessage(socket);
    req.httpVersionMajor = 1;
    req.httpVersionMinor = minor;
    req.httpVersion = `1.${minor}`;
    req.joinDuplicateHeaders = server.joinDuplicateHeaders;
    req.url = url;
    req.method = method;
    req.rawHeaders = rawHeaders;
    if (server.maxHeadersCount > 0) req.rawHeaders = rawHeaders.slice(0, server.maxHeadersCount * 2);
    req.upgrade = isUpgrade || method === 'CONNECT';
    this.incoming = req;
    if (req.upgrade) return;
    this.requests.push(req);

    const res = new server._ServerResponse(req, { highWaterMark: socket.writableHighWaterMark });
    res._keepAliveTimeout = server.keepAliveTimeout;
    res._maxRequestsPerSocket = server.maxRequestsPerSocket;
    res.shouldKeepAlive = res.shouldKeepAlive ? keepsAlive : keepsAlive && minor === 0;
    if (socket._httpMessage) this.waiting.push(res);
    else res.assignSocket(socket);
    res.on('finish', () => this.onResponseEnd(req, res));
    this.dispatch(req, res, minor);
  }

  dispatch(req, res, minor) {
    const { server } = this;
    if (minor === 1) {
      if (server.requireHostHeader && !req.rawHeaders.some((it, i) => i % 2 === 0 && it.toLowerCase() === 'host')) {
        res.writeHead(400, ['Connection', 'close']);
        res.end();
        return;
      }
      this.requestCount++;
      const most = server.maxRequestsPerSocket;
      if (typeof most === 'number' && most > 0) {
        res.maxRequestsOnConnectionReached = most <= this.requestCount;
        if (most < this.requestCount) {
          server.emit('dropRequest', req, this.socket);
          res.writeHead(503);
          res.end();
          return;
        }
      }
      const expect = req.headers.expect;
      if (expect !== undefined) {
        if (hasContinue(expect)) {
          res._expectsContinue = true;
          if (server.listenerCount('checkContinue') > 0) {
            server.emit('checkContinue', req, res);
            return;
          }
          res.writeContinue();
        } else if (server.listenerCount('checkExpectation') > 0) {
          server.emit('checkExpectation', req, res);
          return;
        } else {
          res.writeHead(417);
          res.end();
          return;
        }
      }
    }
    server.emit('request', req, res);
  }

  onRequestEnd(rawTrailers) {
    const req = this.incoming;
    this.incoming = null;
    this.isHeadComplete = false;
    this.startedAt = 0;
    if (req === null) return;
    if (req.upgrade) {
      // CONNECT, which nothing listens for.
      this.socket.destroy();
      return;
    }
    req.complete = true;
    req.rawTrailers = rawTrailers;
    req.push(null);
    _startReading(this.socket);
  }

  onUpgrade(head) {
    const { server, socket } = this;
    const req = this.incoming;
    const event = req.method === 'CONNECT' ? 'connect' : 'upgrade';
    this.detach();
    if (server.listenerCount(event) > 0) {
      socket._readableState.flowing = null;
      server.emit(event, req, socket, head);
    } else socket.destroy();
  }

  onResponseEnd(req, res) {
    const { server, socket } = this;
    this.requests.shift();
    if (!req._isConsumed) req._dump();
    res.detachSocket(socket);
    process.nextTick(emitClose, res);
    if (res._isLast) {
      socket.destroySoon();
      return;
    }
    if (this.waiting.length > 0) {
      this.waiting.shift().assignSocket(socket);
      return;
    }
    if (this.startedAt === 0) this.startedAt = -1;
    if (server.keepAliveTimeout > 0) {
      socket.setTimeout(server.keepAliveTimeout + 1000);
      this.isKeepAliveTimeoutSet = true;
    }
    if (!server.listening && this.isIdle) socket.destroySoon();
  }

  onTimeout = () => {
    const { server, socket } = this;
    const request = this.requests.at(-1);
    const isHeard = [
      request && !request.complete && request.emit('timeout', socket),
      socket._httpMessage?.emit('timeout', socket),
      server.emit('timeout', socket),
    ];
    if (!isHeard.some(Boolean)) socket.destroy();
  };

  onSocketError = (error) => {
    this.fail(error);
  };

  fail(error) {
    const { server, socket } = this;
    socket.removeListener('error', this.onSocketError);
    if (socket.listenerCount('error') === 0) socket.on('error', nop);
    if (server.emit('clientError', error, socket)) return;
    if (socket.writable && !socket._httpMessage?._isHeadSent) {
      const status = { HPE_HEADER_OVERFLOW: 431, HPE_CHUNK_EXTENSIONS_OVERFLOW: 413, ERR_HTTP_REQUEST_TIMEOUT: 408 };
      const code = status[error.code] ?? 400;
      socket.write(`HTTP/1.1 ${code} ${STATUS_CODES[code]}\r\nConnection: close\r\n\r\n`, 'latin1');
    }
    socket.destroy(error);
  }

  onEnd = () => {
    if (this.parse === null) return;
    const events = this.parse(undefined, false);
    if (events.length > 0) {
      this.handle(events);
      return;
    }
    if (!this.server.httpAllowHalfOpen) this.socket.end();
    else if (this.waiting.length > 0) this.waiting.at(-1)._isLast = true;
    else if (this.socket._httpMessage) this.socket._httpMessage._isLast = true;
    else this.socket.end();
  };

  onClose = () => {
    this.server._sockets.delete(this);
    this.parse = null;
    for (const req of this.requests.splice(0)) req.destroy(connectionReset('aborted'));
    this.incoming = null;
    const response = this.socket._httpMessage;
    if (response) emitClose(response);
  };

  onDrain = () => {
    const response = this.socket._httpMessage;
    if (response && !response.finished && response._needsDrain) {
      response._needsDrain = false;
      response.emit('drain');
    }
  };

  /** Ends the connection if its request takes too long. */
  checkTimeouts(now) {
    if (this.startedAt <= 0) return;
    const { headersTimeout, requestTimeout } = this.server;
    const limit = this.isHeadComplete || !(headersTimeout > 0) ? requestTimeout : headersTimeout;
    if (!(limit > 0) || now - this.startedAt < limit) return;
    this.startedAt = 0;
    this.fail(codedError(Error, 'ERR_HTTP_REQUEST_TIMEOUT', 'Request timeout'));
  }
}

function emitClose(message) {
  if (message._closed) return;
  message.destroyed = true;
  message._closed = true;
  message.emit('close');
}

function checkInteger(options, name, otherwise) {
  const value = options[name];
  if (value === undefined) return otherwise;
  if (typeof value !== 'number') throw invalidArgumentType(name, 'of type number', value);
  if (!Number.isInteger(value)) throw outOfRange(name, 'an integer', value);
  if (value < 0) throw outOfRange(name, `>= 0 && <= ${Number.MAX_SAFE_INTEGER}`, value);
  return value;
}

export function Server(options, listener) {
  if (!(this instanceof Server)) return new Server(options, listener);
  let own = options;
  let onRequest = listener;
  if (typeof options === 'function') [own, onRequest] = [{}, options];
  else if (options == null) own = {};
  else if (typeof options !== 'object') {
    throw invalidArgumentType('options', 'of type object', options);
  }
  this._IncomingMessage = own.IncomingMessage || IncomingMessage;
  this._ServerResponse = own.ServerResponse || ServerResponse;
  this.maxHeaderSize = checkInteger(own, 'maxHeaderSize', maxHeaderSize) || maxHeaderSize;
  this.requestTimeout = checkInteger(own, 'requestTimeout', 300_000);
  this.headersTimeout = checkInteger(own, 'headersTimeout', Math.min(60_000, this.requestTimeout || 60_000));
  if (this.requestTimeout > 0 && this.headersTimeout > this.requestTimeout) {
    throw outOfRange('headersTimeout', '<= requestTimeout', own.headersTimeout);
  }
  this.keepAliveTimeout = checkInteger(own, 'keepAliveTimeout', 5000);
  this.connectionsCheckingInterval = checkInteger(own, 'connectionsCheckingInterval', 30_000);
  this.requireHostHeader = own.requireHostHeader ?? true;
  this.joinDuplicateHeaders = own.joinDuplicateHeaders ?? false;
  NetServer.call(this, {
    allowHalfOpen: true,
    noDelay: own.noDelay ?? true,
    keepAlive: own.keepAlive,
    keepAliveInitialDelay: own.keepAliveInitialDelay,
    highWaterMark: own.highWaterMark,
  });
  if (onRequest) this.on('request', onRequest);
  this.httpAllowHalfOpen = false;
  this.timeout = 0;
  this.maxHeadersCount = null;
  this.maxRequestsPerSocket = 0;
  this._sockets = new Set();
  this.on('connection', (socket) => new Connection(this, socket));
  this.on('listening', () => {
    clearInterval(this._checker);
    this._checker = setInterval(() => {
      const now = performance.now();
      for (const connection of this._sockets) connection.checkTimeouts(now);
    }, this.connectionsCheckingInterval).unref();
  });
}
inherit(Server, NetServer, {
  setTimeout(delay, callback) {
    this.timeout = delay;
    if (callback) this.on('timeout', callback);
    return this;
  },
  close(...args) {
    this.closeIdleConnections();
    clearInterval(this._checker);
    NetServer.prototype.close.apply(this, args);
    return this;
  },
  closeAllConnections() {
    for (const { socket } of this._sockets) socket.destroy();
  },
  closeIdleConnections() {
    for (const connection of this._sockets) if (connection.isIdle) connection.socket.destroy();
  },
});

export function createServer(options, listener) {
  return new Server(options, listener);
}

export default {
  IncomingMessage,
  METHODS,
  OutgoingMessage,
  STATUS_CODES,
  Server,
  ServerResponse,
  createServer,
  maxHeaderSize,
  validateHeaderName,
  validateHeaderValue,
};
