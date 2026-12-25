// The requests and responses of `node:http2`'s servers, which look like those of `node:http`.

import { Readable, Stream } from 'stream';
import { checkFunction, checkObject, checkString, codedError, invalidArgumentValue } from 'internal/errors';
import { validateHeaderName } from 'internal/http/messages';
import {
  headersSent,
  infoStatus,
  invalidHeaderValue,
  invalidStatus,
  invalidStream,
  noPseudoHeaders,
  socketManipulation,
} from 'internal/http2/errors';
import { authorityOf, checkRequestPseudo } from 'internal/http2/headers';
import { kSocket } from 'internal/http2/session';
import { kProxySocket, kRequest } from 'internal/http2/stream';

const kHeaders = Symbol('kHeaders');
const kRawHeaders = Symbol('kRawHeaders');
const kRawTrailers = Symbol('kRawTrailers');
const kResponse = Symbol('kResponse');
const kState = Symbol('kState');
const kStream = Symbol('kStream');
const kTrailers = Symbol('kTrailers');
const kAdd = Symbol('kAdd');
const kIsAborted = Symbol('kIsAborted');

const LINK = /^(?:<[^>]*>)(?:\s*;\s*[^;"\s]+(?:=(")?[^;"\s]*\1)?)*$/;

/** Makes what warns of something once. */
function warnsOnce(message) {
  let hasWarned = false;
  return () => {
    if (hasWarned) return;
    hasWarned = true;
    process.emitWarning(message, 'UnsupportedWarning');
  };
}
const warnOfStatusMessage = warnsOnce('Status message is not supported by HTTP/2 (RFC7540 8.1.2.4)');
const warnOfConnection = warnsOnce(
  'The provided connection header is not valid, the value will be dropped from the header and will never be in use.',
);

const isDropped = (name, value) => name === 'connection' && value !== 'trailers';

function checkHeader(name, value) {
  if (name === '' || name.includes(' ')) validateHeaderName(name);
  if ([':status', ':method', ':path', ':authority', ':scheme'].includes(name)) throw noPseudoHeaders();
  if (value === undefined || value === null) throw invalidHeaderValue(value, name);
  if (isDropped(name, value)) warnOfConnection();
}

// The socket of a request, most of which is its stream

const OF_STREAM = new Set(['on', 'once', 'end', 'emit', 'destroy']);
const FORBIDDEN = new Set(['write', 'read', 'pause', 'resume']);

const socketOf = (stream) => stream.session?.[kSocket] ?? stream;

const socketTraps = {
  has(stream, name) {
    return name in stream || name in socketOf(stream);
  },
  get(stream, name) {
    if (OF_STREAM.has(name)) return stream[name].bind(stream);
    if (name === 'writable' || name === 'destroyed') return stream[name];
    if (name === 'readable') return !stream.destroyed && (stream[kRequest] ?? stream).readable;
    if (name === 'setTimeout') {
      const owner = stream.session ?? stream;
      return owner.setTimeout.bind(owner);
    }
    if (FORBIDDEN.has(name)) throw socketManipulation();
    const socket = socketOf(stream);
    const value = socket[name];
    return typeof value === 'function' ? value.bind(socket) : value;
  },
  getPrototypeOf(stream) {
    return Reflect.getPrototypeOf(socketOf(stream));
  },
  set(stream, name, value) {
    if (FORBIDDEN.has(name)) throw socketManipulation();
    if (name === 'setTimeout') (stream.session ?? stream).setTimeout = value;
    else if (OF_STREAM.has(name) || ['writable', 'readable', 'destroyed'].includes(name)) stream[name] = value;
    else socketOf(stream)[name] = value;
    return true;
  },
};

function proxied(stream) {
  if (stream[kProxySocket] === null) stream[kProxySocket] = new Proxy(stream, socketTraps);
  return stream[kProxySocket];
}

// Requests

// These have the stream as `this`.

function onData(chunk) {
  if (this[kRequest] !== undefined && !this[kRequest].push(chunk)) this.pause();
}

function onTrailers(trailers, flags, list) {
  const request = this[kRequest];
  if (request === undefined) return;
  Object.assign(request[kTrailers], trailers);
  request[kRawTrailers].push(...list);
}

function onEnd() {
  this[kRequest]?.push(null);
}

function onAborted() {
  const request = this[kRequest];
  if (request === undefined || request[kState].closed) return;
  request[kIsAborted] = true;
  request.emit('aborted');
}

function onRequestStreamClose() {
  const request = this[kRequest];
  if (request === undefined) return;
  const state = request[kState];
  state.closed = true;
  request.push(null);
  // Nobody reads it, but it still has to end.
  if (!state.didRead && !request._readableState.resumeScheduled) request.resume();
  this[kProxySocket] = null;
  this[kRequest] = undefined;
  request.emit('close');
}

export class Http2ServerRequest extends Readable {
  constructor(stream, headers, options, rawHeaders) {
    super({ autoDestroy: false, ...options });
    this[kState] = { closed: false, didRead: false };
    // The names are those of Node's properties, which `util.inspect` shows.
    this[kHeaders] = headers;
    this[kRawHeaders] = rawHeaders;
    this[kTrailers] = {};
    this[kRawTrailers] = [];
    this[kStream] = stream;
    this[kIsAborted] = false;
    stream[kProxySocket] = null;
    stream[kRequest] = this;
    stream.on('trailers', onTrailers);
    stream.on('end', onEnd);
    // What goes wrong is the business of whoever listens to the stream.
    stream.on('error', () => {});
    stream.on('aborted', onAborted);
    stream.on('close', onRequestStreamClose);
    stream.on('timeout', () => this.emit('timeout'));
    this.on('pause', () => stream.pause());
    this.on('resume', () => stream.resume());
  }

  get aborted() {
    return this[kIsAborted];
  }

  get complete() {
    return this[kIsAborted] || this.readableEnded || this[kState].closed || this[kStream].destroyed;
  }

  get stream() {
    return this[kStream];
  }

  get headers() {
    return this[kHeaders];
  }

  get rawHeaders() {
    return this[kRawHeaders];
  }

  get trailers() {
    return this[kTrailers];
  }

  get rawTrailers() {
    return this[kRawTrailers];
  }

  get httpVersionMajor() {
    return 2;
  }

  get httpVersionMinor() {
    return 0;
  }

  get httpVersion() {
    return '2.0';
  }

  get socket() {
    return proxied(this[kStream]);
  }

  get connection() {
    return this.socket;
  }

  _read() {
    const state = this[kState];
    if (state.didRead) process.nextTick(() => this[kStream].resume());
    else {
      state.didRead = true;
      this[kStream].on('data', onData);
    }
  }

  get method() {
    return this[kHeaders][':method'];
  }

  set method(method) {
    checkString(method, 'method');
    if (method.trim() === '') throw invalidArgumentValue('method', method);
    this[kHeaders][':method'] = method;
  }

  get authority() {
    return authorityOf(this[kHeaders]);
  }

  get scheme() {
    return this[kHeaders][':scheme'];
  }

  get url() {
    return this[kHeaders][':path'];
  }

  set url(url) {
    this[kHeaders][':path'] = url;
  }

  setTimeout(delay, callback) {
    if (!this[kState].closed) this[kStream].setTimeout(delay, callback);
    return this;
  }
}

// Responses

function sendTrailers() {
  this.sendTrailers(this[kResponse][kTrailers]);
}

function onResponseStreamClose() {
  const response = this[kResponse];
  if (response === undefined) return;
  const state = response[kState];
  // A response to HEAD is only over once the program ended it.
  if (this.headRequest !== state.headRequest) return;
  state.closed = true;
  this[kProxySocket] = null;
  this.removeListener('wantTrailers', sendTrailers);
  this[kResponse] = undefined;
  response.emit('finish');
  response.emit('close');
}

export class Http2ServerResponse extends Stream {
  constructor(stream, options) {
    super(options);
    this[kState] = {
      closed: false,
      ending: false,
      destroyed: false,
      headRequest: false,
      sendDate: true,
      statusCode: 200,
    };
    this[kHeaders] = { __proto__: null };
    this[kTrailers] = { __proto__: null };
    this[kStream] = stream;
    stream[kProxySocket] = null;
    stream[kResponse] = this;
    this.writable = true;
    this.req = stream[kRequest];
    stream.on('drain', () => stream[kResponse]?.emit('drain'));
    stream.on('close', onResponseStreamClose);
    stream.on('wantTrailers', sendTrailers);
    stream.on('timeout', () => stream[kResponse]?.emit('timeout'));
  }

  // `node:http`'s responses have these, which other libraries look at.
  get _header() {
    return this.headersSent;
  }

  get writableEnded() {
    return this[kState].ending;
  }

  get finished() {
    return this[kState].ending;
  }

  get socket() {
    return this[kState].closed ? undefined : proxied(this[kStream]);
  }

  get connection() {
    return this.socket;
  }

  get stream() {
    return this[kStream];
  }

  get headersSent() {
    return this[kStream].headersSent;
  }

  get sendDate() {
    return this[kState].sendDate;
  }

  set sendDate(sends) {
    this[kState].sendDate = Boolean(sends);
  }

  get writableCorked() {
    return this[kStream].writableCorked;
  }

  get writableHighWaterMark() {
    return this[kStream].writableHighWaterMark;
  }

  get writableFinished() {
    return this[kStream].writableFinished;
  }

  get writableLength() {
    return this[kStream].writableLength;
  }

  get statusCode() {
    return this[kState].statusCode;
  }

  set statusCode(given) {
    const code = given | 0;
    if (code >= 100 && code < 200) throw infoStatus();
    if (code < 100 || code > 599) throw invalidStatus(code);
    this[kState].statusCode = code;
  }

  get statusMessage() {
    warnOfStatusMessage();
    return '';
  }

  set statusMessage(message) {
    warnOfStatusMessage();
  }

  setTrailer(given, value) {
    checkString(given, 'name');
    const name = given.trim().toLowerCase();
    checkHeader(name, value);
    this[kTrailers][name] = value;
  }

  addTrailers(headers) {
    for (const name of Object.keys(headers)) this.setTrailer(name, headers[name]);
  }

  getHeader(name) {
    checkString(name, 'name');
    return this[kHeaders][name.trim().toLowerCase()];
  }

  getHeaderNames() {
    return Object.keys(this[kHeaders]);
  }

  getHeaders() {
    return Object.assign({ __proto__: null }, this[kHeaders]);
  }

  hasHeader(name) {
    checkString(name, 'name');
    return Object.hasOwn(this[kHeaders], name.trim().toLowerCase());
  }

  removeHeader(given) {
    checkString(given, 'name');
    if (this[kStream].headersSent) throw headersSent();
    const name = given.trim().toLowerCase();
    if (name === 'date') this[kState].sendDate = false;
    else delete this[kHeaders][name];
  }

  setHeader(name, value) {
    checkString(name, 'name');
    if (this[kStream].headersSent) throw headersSent();
    this[kAdd](name, value, false);
  }

  appendHeader(name, value) {
    checkString(name, 'name');
    if (this[kStream].headersSent) throw headersSent();
    this[kAdd](name, value, true);
  }

  [kAdd](given, value, isAppended) {
    const name = given.trim().toLowerCase();
    checkHeader(name, value);
    if (isDropped(name, value)) return;
    if (name[0] === ':') checkRequestPseudo(name);
    else {
      try {
        validateHeaderName(name);
      } catch (error) {
        this.destroy(error);
      }
    }
    const headers = this[kHeaders];
    if (isAppended && headers[name]) headers[name] = [headers[name], value].flat();
    else headers[name] = value;
  }

  flushHeaders() {
    if (!this[kState].closed && !this[kStream].headersSent) this.writeHead(this[kState].statusCode);
  }

  writeHead(statusCode, message, given) {
    const state = this[kState];
    if (state.closed || this[kStream].destroyed || this[kStream].closed) return this;
    if (this[kStream].headersSent) throw headersSent();
    if (typeof message === 'string') warnOfStatusMessage();
    const headers = given === undefined && typeof message === 'object' ? message : given;
    if (Array.isArray(headers)) {
      // As pairs or as names and values in turn. They replace what was set before.
      const isPaired = Array.isArray(headers[0]);
      const list = isPaired ? headers.flatMap(([name, value]) => [name, [value]]) : headers;
      for (let i = 0; i < list.length; i += 2) this.removeHeader(list[i]);
      if (list.length % 2 !== 0) throw invalidArgumentValue('headers', headers);
      for (let i = 0; i < list.length; i += 2) this[kAdd](list[i], isPaired ? list[i + 1][0] : list[i + 1], true);
    } else if (typeof headers === 'object') {
      for (const name of Object.keys(headers)) this[kAdd](name, headers[name], false);
    }
    state.statusCode = statusCode;
    this[kHeaders][':status'] = statusCode;
    this[kStream].respond(this[kHeaders], {
      endStream: state.ending,
      waitForTrailers: true,
      sendDate: state.sendDate,
    });
    return this;
  }

  cork() {
    this[kStream].cork();
  }

  uncork() {
    this[kStream].uncork();
  }

  write(chunk, given, last) {
    const [encoding, callback] = typeof given === 'function' ? ['utf8', given] : [given, last];
    const state = this[kState];
    let error;
    if (state.ending) error = codedError(Error, 'ERR_STREAM_WRITE_AFTER_END', 'write after end');
    else if (state.closed) error = invalidStream();
    else if (state.destroyed) return false;
    if (error) {
      if (typeof callback === 'function') process.nextTick(callback, error);
      this.destroy(error);
      return false;
    }
    if (!this[kStream].headersSent) this.writeHead(state.statusCode);
    return this[kStream].write(chunk, encoding, callback);
  }

  end(...args) {
    let [chunk, encoding, callback] = args;
    if (typeof chunk === 'function') [chunk, callback] = [undefined, chunk];
    else if (typeof encoding === 'function') [encoding, callback] = ['utf8', encoding];
    const stream = this[kStream];
    const state = this[kState];
    if ((state.closed || state.ending) && state.headRequest === stream.headRequest) {
      if (typeof callback === 'function') process.nextTick(callback);
      return this;
    }
    if (chunk !== null && chunk !== undefined) this.write(chunk, encoding);
    state.headRequest = stream.headRequest;
    state.ending = true;
    if (typeof callback === 'function') {
      if (stream.writableEnded) this.once('finish', callback);
      else stream.once('finish', callback);
    }
    if (!stream.headersSent) this.writeHead(state.statusCode);
    if (state.closed || stream.destroyed) onResponseStreamClose.call(stream);
    else stream.end();
    return this;
  }

  destroy(error) {
    if (this[kState].destroyed) return;
    this[kState].destroyed = true;
    this[kStream].destroy(error);
  }

  setTimeout(delay, callback) {
    if (!this[kState].closed) this[kStream].setTimeout(delay, callback);
  }

  createPushResponse(headers, callback) {
    checkFunction(callback, 'callback');
    if (this[kState].closed) {
      process.nextTick(callback, invalidStream());
      return;
    }
    this[kStream].pushStream(headers, {}, (error, stream) => {
      if (error) callback(error);
      else callback(null, new Http2ServerResponse(stream));
    });
  }

  writeContinue() {
    if (this[kStream].headersSent || this[kState].closed) return false;
    this[kStream].additionalHeaders({ ':status': 100 });
    return true;
  }

  writeEarlyHints(hints) {
    checkObject(hints, 'hints');
    const { link, ...headers } = hints;
    const links = Array.isArray(link) ? link : [link];
    for (const it of links) {
      if (it === undefined || !LINK.test(it)) {
        const reason = 'must be an array or string of format "</styles.css>; rel=preload; as=style"';
        throw invalidArgumentValue('hints', it, reason);
      }
    }
    if (links.length === 0 || this[kStream].headersSent || this[kState].closed) return false;
    this[kStream].additionalHeaders({ ...headers, ':status': 103, 'Link': links.join(', ') });
    return true;
  }
}

/** Makes a request and a response of a stream, and tells the program of them. */
export function onServerStream(server, Request, Response, stream, headers, flags, rawHeaders) {
  const request = new Request(stream, headers, undefined, rawHeaders);
  const response = new Response(stream);
  const refuse = (status) => {
    response.statusCode = status;
    response.end();
  };
  const { expect } = headers;
  if (headers[':method'] === 'CONNECT') {
    if (!server.emit('connect', request, response)) refuse(405);
  } else if (expect === '100-continue') {
    if (server.listenerCount('checkContinue') > 0) server.emit('checkContinue', request, response);
    else {
      response.writeContinue();
      server.emit('request', request, response);
    }
  } else if (expect === undefined) server.emit('request', request, response);
  else if (server.listenerCount('checkExpectation') > 0) server.emit('checkExpectation', request, response);
  else refuse(417);
}
