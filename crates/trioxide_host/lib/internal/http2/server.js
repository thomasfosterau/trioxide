// The servers of `node:http2`: their streams, their sessions and `createServer`.

import { captureRejectionSymbol } from 'events';
import { Server } from 'net';
import {
  checkFunction,
  checkInteger,
  checkString,
  codedError,
  invalidArgumentType,
  invalidArgumentValue,
  outOfRange,
} from 'internal/errors';
import { Http2ServerRequest, Http2ServerResponse, onServerStream } from 'internal/http2/compat';
import {
  NghttpError,
  alternativeLength,
  alternativeOrigin,
  checkOptionalArray,
  checkOptionalObject,
  headersAfterRespond,
  headersSent,
  invalidInfoStatus,
  invalidOrigin,
  invalidSession,
  invalidStatus,
  invalidStream,
  nestedPush,
  originLength,
  outOfStreams,
  payloadForbidden,
  pushDisabled,
  switchingProtocols,
} from 'internal/http2/errors';
import {
  authorityOf,
  checkRequestPseudo,
  checkResponsePseudo,
  kAuthority,
  kProtocol,
  kSensitiveHeaders,
  writeHeaders,
} from 'internal/http2/headers';
import { Http2Session, kAcceptStream } from 'internal/http2/session';
import { checkCustomIds, checkSettings } from 'internal/http2/settings';
import {
  Http2Stream,
  kHandle,
  kId,
  kInfoHeaders,
  kInit,
  kProceed,
  kRawHeaders,
  kSentHeaders,
  kSession,
  kState,
  kUpdateTimer,
} from 'internal/http2/stream';
import { required } from 'internal/optional';
import { date } from 'native:http';

export const kOptions = Symbol('kOptions');
const kServer = Symbol('kServer');

/** The longest value of the frames for origins, with the origin of the first. */
const LONGEST_VALUE = 2 ** 14 - 2;
const STREAM_ID_NOT_AVAILABLE = -509;
const STREAM_CLOSED = -510;
const UINT32 = 2 ** 32 - 1;

/** Statuses of responses without a body. */
const hasNoBody = (status) => status === 204 || status === 205 || status === 304;

function checkResponse(headers, status) {
  if (status < 200 || status > 599) throw invalidStatus(status);
  const sensitive = headers[kSensitiveHeaders];
  if (sensitive !== undefined && !Array.isArray(sensitive)) {
    throw invalidArgumentValue('headers[http2.neverIndex]', sensitive);
  }
}

/** A response's headers from an object, with a status and a date. */
export function responseHeaders(given, { sendDate }) {
  checkOptionalObject(given, 'headers', 'an instance of Object or Array');
  const headers = { __proto__: null };
  if (given !== undefined) {
    for (const name of Object.keys(given)) headers[name] = given[name];
    headers[kSensitiveHeaders] = given[kSensitiveHeaders];
  }
  headers[':status'] = headers[':status'] | 0 || 200;
  if (sendDate ?? true) headers.date ??= date();
  checkResponse(headers, headers[':status']);
  return headers;
}

/** The same with a list of names and values in turn, which this adds to. Returns the status. */
function fillResponseList(headers, { sendDate }) {
  let status;
  let hasDate = false;
  for (let i = 0; i < headers.length; i += 2) {
    const name = headers[i].toLowerCase();
    if (name === ':status') status = headers[i + 1] | 0;
    else if (name === 'date') hasDate = true;
  }
  if (!status) {
    status = 200;
    headers.unshift(':status', status);
  }
  if (!hasDate && (sendDate ?? true)) headers.push('date', date());
  checkResponse(headers, status);
  return status;
}

const files = (name) => required('http2Files', `http2stream.${name}()`);

export class ServerHttp2Stream extends Http2Stream {
  constructor(session, handle, headers) {
    super(session, {});
    this[kInit](handle);
    this[kProtocol] = headers[':scheme'];
    this[kAuthority] = authorityOf(headers);
  }

  get pushAllowed() {
    return !this.destroyed && !this.closed && !this.session.closed && !this.session.destroyed
      && this.session.remoteSettings.enablePush;
  }

  pushStream(given, ...args) {
    if (!this.pushAllowed) throw pushDisabled();
    if (this[kId] % 2 === 0) throw nestedPush();
    this[kUpdateTimer]();
    const [options, callback] = typeof args[0] === 'function' ? [undefined, args[0]] : args;
    checkFunction(callback, 'callback');
    checkOptionalObject(options, 'options');
    checkOptionalObject(given, 'headers');
    const headers = Object.assign({ __proto__: null }, given);
    headers[':method'] ??= 'GET';
    if (authorityOf(headers) === undefined) headers[':authority'] = this[kAuthority];
    headers[':scheme'] ??= this[kProtocol];
    headers[':path'] ??= '/';
    const isHead = headers[':method'] === 'HEAD';

    const handle = this[kHandle].push(writeHeaders(headers, checkRequestPseudo));
    if (typeof handle === 'number') {
      let error = new NghttpError(handle);
      if (handle === STREAM_ID_NOT_AVAILABLE) error = outOfStreams();
      else if (handle === STREAM_CLOSED) error = invalidStream();
      process.nextTick(callback, error);
      return;
    }
    const stream = new ServerHttp2Stream(this[kSession], handle, headers);
    stream[kSentHeaders] = headers;
    // Nothing is received in it.
    stream.push(null);
    if (options?.endStream || isHead) stream.end();
    if (isHead) stream[kState].isHeadRequest = true;
    process.nextTick(callback, null, stream, headers, 0);
  }

  respond(given, options) {
    this._checkResponse();
    checkOptionalObject(options, 'options');
    const own = { ...options };
    this[kUpdateTimer]();
    const state = this[kState];
    if (own.waitForTrailers) state.hasTrailers = true;

    let headers = given;
    let status;
    if (Array.isArray(given)) {
      status = fillResponseList(headers, own);
      this[kRawHeaders] = headers;
    } else {
      headers = responseHeaders(given, own);
      status = headers[':status'];
      this[kSentHeaders] = headers;
    }
    const text = writeHeaders(headers, checkResponsePseudo);
    state.areHeadersSent = true;
    if (own.endStream || hasNoBody(status) || this.headRequest) this.end();
    this[kHandle].respond(text, Boolean(own.endStream), Boolean(own.waitForTrailers));
  }

  _checkResponse() {
    if (this.destroyed || this.closed) throw invalidStream();
    if (this.headersSent) throw headersSent();
  }

  /** Prepares what the methods for files share. Returns the options and the headers. */
  _prepareFile(given, options) {
    checkOptionalObject(options, 'options');
    const own = { ...options };
    for (const [name, type] of [['offset', 'number'], ['length', 'number'], ['statCheck', 'function']]) {
      if (own[name] !== undefined && typeof own[name] !== type) {
        throw invalidArgumentValue(`options.${name}`, own[name]);
      }
    }
    if (own.waitForTrailers) this[kState].hasTrailers = true;
    this[kUpdateTimer]();
    const headers = responseHeaders(given, own);
    if (hasNoBody(headers[':status']) || this.headRequest) throw payloadForbidden(headers[':status']);
    return [own, headers];
  }

  respondWithFD(fd, headers, options) {
    this._checkResponse();
    files('respondWithFD').respondWithDescriptor(this, fd, () => this._prepareFile(headers, options));
  }

  respondWithFile(path, headers, options) {
    this._checkResponse();
    files('respondWithFile').respondWithPath(this, path, ...this._prepareFile(headers, options));
  }

  additionalHeaders(given) {
    if (this.destroyed || this.closed) throw invalidStream();
    if (this.headersSent) throw headersAfterRespond();
    checkOptionalObject(given, 'headers');
    const headers = Object.assign({ __proto__: null }, given);
    if (headers[':status'] != null) {
      headers[':status'] |= 0;
      const status = headers[':status'];
      if (status === 101) throw switchingProtocols();
      if (status < 100 || status >= 200) throw invalidInfoStatus(status);
    }
    this[kUpdateTimer]();
    const text = writeHeaders(headers, checkResponsePseudo);
    (this[kInfoHeaders] ??= []).push(headers);
    this[kHandle].info(text);
  }
}
// What is written before a response begins one.
ServerHttp2Stream.prototype[kProceed] = ServerHttp2Stream.prototype.respond;

/** The origin of something that has one, or `undefined`. */
function originOf(value) {
  if (typeof value === 'string') {
    try {
      return new URL(value).origin;
    } catch {
      throw Object.assign(codedError(TypeError, 'ERR_INVALID_URL', 'Invalid URL'), { input: value });
    }
  }
  return value !== null && typeof value === 'object' ? value.origin : undefined;
}

export class ServerHttp2Session extends Http2Session {
  constructor(options, socket, server) {
    super(true, options, socket);
    this[kServer] = server;
  }

  get server() {
    return this[kServer];
  }

  [kAcceptStream](handle, headers, isEnd) {
    const stream = new ServerHttp2Stream(this, handle, headers);
    if (isEnd) stream.push(null);
    if (headers[':method'] === 'HEAD') {
      // Its response has no body.
      stream.end();
      stream[kState].isHeadRequest = true;
    }
    return stream;
  }

  altsvc(value, originOrStream) {
    if (this.destroyed) throw invalidSession();
    let id = 0;
    let origin = '';
    if (typeof originOrStream === 'number') {
      if (originOrStream >>> 0 !== originOrStream || originOrStream === 0) {
        throw outOfRange('originOrStream', `> 0 && < ${2 ** 32}`, originOrStream);
      }
      id = originOrStream;
    } else if (originOrStream !== undefined) {
      origin = originOf(originOrStream);
      if (typeof origin !== 'string') {
        const expected = 'one of type string, number, or object or an instance of URL';
        throw invalidArgumentType('originOrStream', expected, originOrStream);
      }
      if (origin === 'null' || origin.length === 0) throw alternativeOrigin();
    }
    checkString(value, 'alt');
    if (!/^[\x09\x20-\x5b\x5d-\x7e\x80-\xff]*$/.test(value)) {
      throw codedError(TypeError, 'ERR_INVALID_CHAR', 'Invalid character in alt');
    }
    if (value.length + origin.length > LONGEST_VALUE) throw alternativeLength();
    this[kHandle].altsvc(id, origin, value);
  }

  origin(...given) {
    if (this.destroyed) throw invalidSession();
    if (given.length === 0) return;
    const origins = given.map((it) => {
      const origin = it != null && ['string', 'object'].includes(typeof it) ? originOf(it) : it;
      checkString(origin, 'origin');
      if (origin === 'null') throw invalidOrigin();
      return origin;
    });
    if (origins.join('').length > LONGEST_VALUE) throw originLength();
    this[kHandle].origin(origins);
  }
}

// Servers

/** Turns the socket of a new connection into a session. */
export function serve(server, socket) {
  const options = server[kOptions];
  const session = new ServerHttp2Session(options, socket, server);
  session.on('stream', (...args) => server.emit('stream', ...args));
  session.on('error', (error) => server.emit('sessionError', error, session));
  session.on('priority', (...args) => server.emit('priority', ...args));
  if (server.timeout) {
    session.setTimeout(server.timeout, () => {
      if (!session.destroyed && !session.closed && !server.emit('timeout', session)) session.destroy();
    });
  }
  server.emit('session', session);
}

export function checkedOptions(given) {
  checkOptionalObject(given, 'options');
  const options = { ...given };
  checkOptionalObject(options.settings, 'options.settings');
  options.settings = { ...options.settings };
  checkOptionalArray(options.remoteCustomSettings, 'options.remoteCustomSettings');
  if (options.remoteCustomSettings) {
    options.remoteCustomSettings = [...options.remoteCustomSettings];
    checkCustomIds(options.remoteCustomSettings);
  }
  for (const name of ['maxSessionInvalidFrames', 'maxSessionRejectedStreams', 'unknownProtocolTimeout']) {
    if (options[name] !== undefined) checkInteger(options[name], name, 0, UINT32);
  }
  options.unknownProtocolTimeout ??= 10_000;
  options.Http2ServerRequest ||= Http2ServerRequest;
  options.Http2ServerResponse ||= Http2ServerResponse;
  return options;
}

/** Sets a server up: requests and responses are only made for programs that listen for them. */
export function initialize(server, options, onRequest) {
  server[kOptions] = options;
  server.timeout = 0;
  server.on('newListener', function setUp(event) {
    if (event !== 'request') return;
    server.removeListener('newListener', setUp);
    server.on('stream', (...args) => {
      onServerStream(server, options.Http2ServerRequest, options.Http2ServerResponse, ...args);
    });
  });
  if (typeof onRequest === 'function') server.on('request', onRequest);
}

/** What servers have with and without TLS. */
export const serverMembers = {
  setTimeout(delay, callback) {
    this.timeout = delay;
    if (callback !== undefined) {
      checkFunction(callback, 'callback');
      this.on('timeout', callback);
    }
    return this;
  },
  updateSettings(settings) {
    checkOptionalObject(settings, 'settings');
    checkSettings(settings);
    this[kOptions].settings = { ...this[kOptions].settings, ...settings };
  },
};

class Http2Server extends Server {
  constructor(given, onRequest) {
    const options = checkedOptions(given);
    super(options, (socket) => serve(this, socket));
    initialize(this, options, onRequest);
  }

  [captureRejectionSymbol](error, event, ...args) {
    if (event === 'stream') {
      const [stream] = args;
      if (stream.sentHeaders) stream.destroy(error);
      else {
        stream.respond({ ':status': 500 });
        stream.end();
      }
    } else if (event === 'request') {
      const [, response] = args;
      if (response.headersSent || response.finished) {
        response.destroy();
        return;
      }
      for (const name of response.getHeaderNames()) response.removeHeader(name);
      response.statusCode = 500;
      response.end('Internal Server Error');
    } else if (event === 'connection') args[0].destroy(error);
    else this.emit('error', error);
  }
}
Object.defineProperties(Http2Server.prototype, Object.getOwnPropertyDescriptors(serverMembers));

export function createServer(options, onRequest) {
  return typeof options === 'function' ? new Http2Server({}, options) : new Http2Server(options, onRequest);
}

export function performServerHandshake(socket, options = {}) {
  return new ServerHttp2Session(checkedOptions(options), socket, undefined);
}
