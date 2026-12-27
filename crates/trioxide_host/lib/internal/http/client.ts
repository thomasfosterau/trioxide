// `http.request`: a request and the response to it, on a connection of an `http.Agent`.

import { _startReading, _stopReading, kConsume } from 'internal/net';
import { connect } from 'net';
import { finished } from 'stream';
import { URL, urlToHttpOptions } from 'url';
import {
  AbortError,
  checkBoolean,
  checkInteger,
  checkString,
  codedError,
  invalidArgumentType,
  outOfRange,
} from 'internal/errors';
import { Agent } from 'internal/http/agent';
import {
  IncomingMessage,
  OutgoingMessage,
  connectionReset,
  headersSent,
  inherit,
  onDrain,
  storeHead,
} from 'internal/http/messages';
import { provide, provided } from 'internal/optional';
import { client_parser, is_token } from 'native:http';

// What a parser reports, see `Event` in `trioxide_host::http`.
const HEAD = 0;
const BODY = 1;
const END = 2;
const ERROR = 3;

/** The default agents, which programs can replace. `https` adds its own. */
export const agents = {
  __proto__: null,
  http: new Agent({ keepAlive: true, scheduling: 'lifo', timeout: 5000 }),
};

const WITHOUT_BODY = ['GET', 'HEAD', 'DELETE', 'OPTIONS', 'TRACE', 'CONNECT'];
const TIMEOUT_MAX = 2 ** 31 - 1;

const kError = Symbol('kError');
const kParse = Symbol('kParse');
/** Of a request, what the performance timeline is told once there's a response */
const kTiming = Symbol('kTiming');

function checkHost(host, name) {
  if (host == null || typeof host === 'string') return host;
  throw invalidArgumentType(`options.${name}`, 'of type string or one of undefined or null', host);
}

function checkTimeout(delay, name) {
  if (typeof delay !== 'number') throw invalidArgumentType(name, 'of type number', delay);
  if (delay < 0 || !Number.isFinite(delay)) throw outOfRange(name, 'a non-negative finite number', delay);
  return Math.min(delay, TIMEOUT_MAX);
}

/** Sorts out the arguments: a URL, options and a callback, any of which can be missing. */
export function normalize(input, options, callback) {
  let url = null;
  if (typeof input === 'string') url = urlToHttpOptions(new URL(input));
  else if (input instanceof URL) url = urlToHttpOptions(input);
  else return normalizeOptions({}, input, options);
  return normalizeOptions(url, options, callback);
}

function normalizeOptions(url, options, callback) {
  return typeof options === 'function' ? [url, options] : [Object.assign(url, options), callback];
}

function chooseAgent(options, defaultAgent) {
  const { agent } = options;
  if (agent === false) return new defaultAgent.constructor();
  if (agent == null) return typeof options.createConnection === 'function' ? agent : defaultAgent;
  if (typeof agent.addRequest === 'function') return agent;
  throw invalidArgumentType('options.agent', 'one of Agent-like Object, undefined, or false', agent);
}

function hostHeader(host, port, defaultPort) {
  const isAddress = host.split(':').length > 2 && !host.startsWith('[');
  const name = isAddress ? `[${host}]` : host;
  return port && Number(port) !== defaultPort ? `${name}:${port}` : name;
}

function listenForAbort(request, signal) {
  if (typeof signal !== 'object' || !('aborted' in signal)) {
    throw invalidArgumentType('signal', 'an instance of AbortSignal', signal);
  }
  const abort = () => request.destroy(new AbortError(undefined, { cause: signal.reason }));
  if (signal.aborted) {
    abort();
    return;
  }
  signal.addEventListener('abort', abort, { once: true });
  request.once('close', () => signal.removeEventListener('abort', abort));
}

export function ClientRequest(input, options, callback) {
  OutgoingMessage.call(this);
  const [own, onResponse] = normalize(input, options, callback);
  const defaultAgent = own._defaultAgent || agents.http;
  this.agent = chooseAgent(own, defaultAgent);
  const protocol = own.protocol || defaultAgent.protocol;
  const expected = this.agent?.protocol || defaultAgent.protocol;
  if (own.path && /[^\u0021-\u00ff]/.test(String(own.path))) {
    throw codedError(TypeError, 'ERR_UNESCAPED_CHARACTERS', 'Request path contains unescaped characters');
  }
  if (protocol !== expected) {
    throw codedError(
      TypeError,
      'ERR_INVALID_PROTOCOL',
      `Protocol "${protocol}" not supported. Expected "${expected}"`,
    );
  }
  const defaultPort = own.defaultPort || this.agent?.defaultPort;
  const { signal, ...given } = { __proto__: null, ...own };
  given.port = own.port || defaultPort || 80;
  given.host = checkHost(own.hostname, 'hostname') || checkHost(own.host, 'host') || 'localhost';
  const hasDefaults = own.setDefaultHeaders !== false;
  this._state.isConnectionRemoved = !hasDefaults;
  this._state.isLengthRemoved = !hasDefaults;
  this._state.isCodingRemoved = !hasDefaults;
  this.socketPath = own.socketPath;
  if (own.timeout !== undefined) this.timeout = checkTimeout(own.timeout, 'timeout');
  if (signal) listenForAbort(this, signal);
  if (own.method != null) checkString(own.method, 'options.method');
  if (own.method && !is_token(own.method)) {
    throw codedError(TypeError, 'ERR_INVALID_HTTP_TOKEN', `Method must be a valid HTTP token ["${own.method}"]`);
  }
  this.method = own.method ? own.method.toUpperCase() : 'GET';
  if (own.maxHeaderSize !== undefined) checkInteger(own.maxHeaderSize, 'maxHeaderSize', 0);
  this.maxHeaderSize = own.maxHeaderSize;
  if (own.insecureHTTPParser !== undefined) checkBoolean(own.insecureHTTPParser, 'options.insecureHTTPParser');
  this.insecureHTTPParser = own.insecureHTTPParser;
  if (own.joinDuplicateHeaders !== undefined) {
    checkBoolean(own.joinDuplicateHeaders, 'options.joinDuplicateHeaders');
  }
  this.joinDuplicateHeaders = own.joinDuplicateHeaders;
  this.path = own.path || '/';
  if (onResponse) this.once('response', onResponse);
  this.useChunkedEncodingByDefault = !WITHOUT_BODY.includes(this.method);
  this._isResponseEnded = false;
  this.res = null;
  this.aborted = false;
  this.timeoutCb = null;
  this.upgradeOrConnect = false;
  this.maxHeadersCount = null;
  this.reusedSocket = false;
  this.host = given.host;
  this.protocol = protocol;
  if (this.agent) {
    // A connection that the agent won't use again needn't stay open.
    this.shouldKeepAlive = Boolean(this.agent.keepAlive) || Number.isFinite(this.agent.maxSockets);
    this._state.isLast = !this.shouldKeepAlive;
  }
  this._setHeaders(own, given, defaultPort);
  if (this.agent) this.agent.addRequest(this, given);
  else this._connect(given);
}

inherit(ClientRequest, OutgoingMessage, {
  _setHeaders(options, { host, port }, defaultPort) {
    const { headers, auth } = options;
    if (Array.isArray(headers)) {
      this._writeHead(headers);
      return;
    }
    if (headers) for (const name of Object.keys(headers)) this.setHeader(name, headers[name]);
    const setsHost = options.setHost === undefined ? options.setDefaultHeaders !== false : options.setHost;
    if (setsHost && !this.getHeader('host')) this.setHeader('Host', hostHeader(host, port, defaultPort));
    if (auth && !this.getHeader('Authorization')) {
      this.setHeader('Authorization', `Basic ${Buffer.from(auth).toString('base64')}`);
    }
    if (this.getHeader('expect')) this._writeHead(this._state.headers);
  },
  _writeHead(headers) {
    storeHead(this, `${this.method} ${this.path} HTTP/1.1\r\n`, headers);
  },
  _finish() {
    OutgoingMessage.prototype._finish.call(this);
    if (provided('timeline')?.isObserved('http')) {
      const url = `${this.protocol}//${this.host}${this.path}`;
      this[kTiming] = { startTime: performance.now(), req: { method: this.method, url, headers: this.getHeaders() } };
    }
  },
  _implicitHeader() {
    if (this._header) throw headersSent('render');
    this._writeHead(this._state.headers);
  },
  /** Connects without an agent. */
  _connect(given) {
    this._state.isLast = true;
    this.shouldKeepAlive = false;
    const options = { ...given, path: given.socketPath };
    if (typeof options.createConnection !== 'function') {
      this.onSocket(connect(options));
      return;
    }
    let isCreated = false;
    const onCreate = (error, socket) => {
      if (isCreated) return;
      isCreated = true;
      if (error) process.nextTick(() => this.emit('error', error));
      else this.onSocket(socket);
    };
    try {
      const socket = options.createConnection(options, onCreate);
      if (socket) onCreate(null, socket);
    } catch (error) {
      onCreate(error);
    }
  },
  abort() {
    if (this.aborted) return;
    this.aborted = true;
    process.nextTick(() => this.emit('abort'));
    this.destroy();
  },
  destroy(error) {
    if (this.destroyed) return this;
    this.destroyed = true;
    this.res?._dump();
    this[kError] = error;
    this._state.errored = error;
    this.socket?.destroy(error);
    return this;
  },
  onSocket(socket, error) {
    process.nextTick(onSocket, this, socket, error);
  },
  setTimeout(delay, callback) {
    if (this._isResponseEnded) return this;
    listenForTimeout(this);
    const own = checkTimeout(delay, 'msecs');
    if (callback) this.once('timeout', callback);
    const set = (socket) => {
      if (socket.connecting) socket.once('connect', () => socket.setTimeout(own));
      else socket.setTimeout(own);
    };
    if (this.socket) set(this.socket);
    else this.once('socket', set);
    return this;
  },
  clearTimeout(callback) {
    this.setTimeout(0, callback);
  },
  setNoDelay(isOn) {
    whenConnected(this, (socket) => socket.setNoDelay(isOn));
  },
  setSocketKeepAlive(isOn, delay) {
    whenConnected(this, (socket) => socket.setKeepAlive(isOn, delay));
  },
});

function whenConnected(request, act) {
  const onConnected = (socket) => {
    if (socket.writable) act(socket);
    else socket.once('connect', () => act(socket));
  };
  if (request.socket) onConnected(request.socket);
  else request.once('socket', onConnected);
}

function onRequestTimeout() {
  this._httpMessage?.emit('timeout');
}

function onResponseTimeout() {
  this._httpMessage?.res?.emit('timeout');
}

function listenForTimeout(request) {
  if (request.timeoutCb) return;
  // An agent takes it off again.
  request.timeoutCb = onRequestTimeout;
  if (request.socket) request.socket.once('timeout', onRequestTimeout);
  else request.on('socket', (socket) => socket.once('timeout', onRequestTimeout));
}

// The connection of a request

function onSocket(request, socket, error) {
  if (!request.destroyed && !error) {
    attach(request, socket);
    request._flush();
    return;
  }
  request.destroyed = true;
  const fail = (reason) => {
    const own = reason || (request.aborted ? undefined : connectionReset('socket hang up'));
    if (own) request.emit('error', own);
    request._state.isClosed = true;
    request.emit('close');
  };
  if (!socket) fail(error || request[kError]);
  else if (!error && request.agent && !socket.destroyed) {
    socket.emit('free');
    fail(request[kError]);
  } else {
    finished(socket.destroy(error || request[kError]), (reason) => {
      fail((reason?.code === 'ERR_STREAM_PREMATURE_CLOSE' ? undefined : reason) || error);
    });
  }
}

function attach(request, socket) {
  request.socket = socket;
  socket._httpMessage = request;
  socket[kParse] = client_parser(request.maxHeaderSize || undefined, request.method);
  if (kConsume in socket) socket[kConsume] = (data) => onData.call(socket, data);
  else socket.on('data', onData);
  socket.on('error', onError);
  socket.on('end', onEnd);
  socket.on('close', onClose);
  socket.on('drain', onDrain);
  if (kConsume in socket && !socket.connecting) _startReading(socket);
  if (request.timeout !== undefined || request.agent?.options?.timeout) listenForTimeout(request);
  request.emit('socket', socket);
}

/** Nothing more on the connection is for the request. */
function stopParsing(socket) {
  socket[kParse] = null;
  if (kConsume in socket) socket[kConsume] = null;
  else socket.removeListener('data', onData);
  socket.removeListener('end', onEnd);
  socket.removeListener('drain', onDrain);
}

function onClose() {
  const request = this._httpMessage;
  const { res } = request;
  request.destroyed = true;
  if (res) {
    if (!res.complete) res.destroy(connectionReset('aborted'));
    request._state.isClosed = true;
    request.emit('close');
    if (!res.aborted && res.readable) res.push(null);
  } else {
    if (!this._hadError) {
      this._hadError = true;
      request.emit('error', connectionReset('socket hang up'));
    }
    request._state.isClosed = true;
    request.emit('close');
  }
  request._state.waiting.length = 0;
  finishParsing(this, request);
}

function onError(error) {
  const request = this._httpMessage;
  if (request) {
    this._hadError = true;
    request.emit('error', error);
  }
  finishParsing(this, request);
  this.destroy();
}

function onEnd() {
  const request = this._httpMessage;
  if (!request.res && !this._hadError) {
    this._hadError = true;
    request.emit('error', connectionReset('socket hang up'));
  }
  finishParsing(this, request);
  this.destroy();
}

/** The end of the connection is the end of a response that doesn't say where it ends. */
function finishParsing(socket, request) {
  const parse = socket[kParse];
  if (!parse) return;
  stopParsing(socket);
  if (request) handle(socket, request, parse(undefined));
}

function onData(data) {
  handle(this, this._httpMessage, this[kParse](data));
}

function handle(socket, request, events) {
  for (let i = 0; i < events.length; ) {
    switch (events[i]) {
      case HEAD: {
        const [status, reason, rawHeaders, staysOpen, minor, isUpgrade] = events.slice(i + 1, i + 7);
        if (request.res) {
          // Nobody asked for a second response.
          socket.destroy();
          return;
        }
        const response = new IncomingMessage(socket);
        response.httpVersionMajor = 1;
        response.httpVersionMinor = minor;
        response.httpVersion = `1.${minor}`;
        response.joinDuplicateHeaders = request.joinDuplicateHeaders;
        const most = request.maxHeadersCount;
        response.rawHeaders = most > 0 ? rawHeaders.slice(0, most * 2) : rawHeaders;
        response.statusCode = status;
        response.statusMessage = reason;
        response.upgrade = isUpgrade;
        if (isUpgrade) {
          onUpgrade(socket, request, response, events[i + 8]);
          return;
        }
        if (status < 200 && status !== 101) onInformation(request, response);
        else onResponse(socket, request, response, staysOpen);
        i += 7;
        break;
      }
      case BODY: {
        const { res } = request;
        if (!res._isDumped && !res.push(events[i + 1])) {
          if (kConsume in socket) _stopReading(socket);
          else socket.pause();
        }
        i += 2;
        break;
      }
      case END: {
        const { res } = request;
        res.complete = true;
        res.rawTrailers = events[i + 1];
        const isDone = events.length === i + 2;
        if (isDone && socket[kParse]) stopParsing(socket);
        res.push(null);
        i += 2;
        break;
      }
      case ERROR: {
        const error = new Error(`Parse Error: ${events[i + 2]}`);
        Object.assign(error, { code: events[i + 1], reason: events[i + 2] });
        if (socket[kParse]) stopParsing(socket);
        socket.destroy();
        socket._hadError = true;
        request.emit('error', error);
        return;
      }
    }
  }
}

function onInformation(request, response) {
  if (response.statusCode === 100) request.emit('continue');
  const { statusCode, statusMessage, httpVersion, httpVersionMajor, httpVersionMinor, headers, rawHeaders } = response;
  request.emit('information', {
    statusCode,
    statusMessage,
    httpVersion,
    httpVersionMajor,
    httpVersionMinor,
    headers,
    rawHeaders,
  });
}

function onUpgrade(socket, request, response, head) {
  request.res = response;
  if (request.timeoutCb) socket.removeListener('timeout', request.timeoutCb);
  stopParsing(socket);
  const event = request.method === 'CONNECT' ? 'connect' : 'upgrade';
  if (request.listenerCount(event) === 0) {
    socket.destroy();
    return;
  }
  request.upgradeOrConnect = true;
  socket.emit('agentRemove');
  socket.removeListener('close', onClose);
  socket.removeListener('error', onError);
  socket._httpMessage = null;
  socket._readableState.flowing = null;
  request.emit(event, response, socket, head);
  request.destroyed = true;
  request._state.isClosed = true;
  request.emit('close');
}

function onResponse(socket, request, response, staysOpen) {
  if (!staysOpen) request.shouldKeepAlive = false;
  if (request[kTiming] !== undefined) {
    const { startTime, req } = request[kTiming];
    const { statusCode, statusMessage, headers } = response;
    provided('timeline').finish('HttpClient', 'http', startTime, { req, res: { statusCode, statusMessage, headers } });
  }
  request.res = response;
  response.req = request;
  response.on('end', onResponseEnd);
  request.on('finish', onRequestFinish);
  socket.on('timeout', onResponseTimeout);
  // Without a listener nobody can read the body.
  if (request.aborted || !request.emit('response', response)) response._dump();
}

function onResponseEnd() {
  const request = this.req;
  const { socket } = request;
  if (socket) {
    if (request.timeoutCb) socket.removeListener('timeout', onRequestTimeout);
    socket.removeListener('timeout', onResponseTimeout);
  }
  request._isResponseEnded = true;
  if (!request.shouldKeepAlive) {
    if (!socket.writable) return;
    if (typeof socket.destroySoon === 'function') socket.destroySoon();
    else socket.end();
  } else if (request.writableFinished && !this.aborted) release(request);
}

/** The response can end before the request does. */
function onRequestFinish() {
  if (this.shouldKeepAlive && this._isResponseEnded && !this.destroyed) release(this);
}

/** Gives the connection back to the agent. */
function release(request) {
  const { socket } = request;
  if (request.timeoutCb) {
    socket.setTimeout(0, request.timeoutCb);
    request.timeoutCb = null;
  }
  if (socket[kParse]) stopParsing(socket);
  socket.removeListener('close', onClose);
  socket.removeListener('error', onError);
  // The program's own listeners come first.
  process.nextTick(() => {
    request._state.isClosed = true;
    request.emit('close');
    request.socket?.emit('free');
  });
  request.destroyed = true;
  if (request.res) request.res.socket = null;
}

export function request(url, options, callback) {
  return new ClientRequest(url, options, callback);
}

export function get(url, options, callback) {
  const own = request(url, options, callback);
  own.end();
  return own;
}

provide('httpClient', { Agent, ClientRequest, agents, get, globalAgent: agents.http, request });
