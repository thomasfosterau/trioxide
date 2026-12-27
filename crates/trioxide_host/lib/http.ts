// node:http: servers and their responses. As in Node a connection's requests are answered in
// order, and a response is framed by what is known when its head is sent. The client is in
// `internal/http/client`, for the programs that use it.

import { _consume, _startReading, _stopReading } from 'internal/net';
import { Server as NetServer } from 'net';
import {
  checkInteger,
  codedError,
  invalidArgumentType,
  invalidArgumentValue,
  outOfRange,
} from 'internal/errors';
import {
  IncomingMessage,
  OutgoingMessage,
  OutgoingState,
  connectionReset,
  emitClose,
  hasChunked,
  hasContinue,
  headersSent,
  inherit,
  nop,
  onDrain,
  storeHead,
  validateHeaderName,
  validateHeaderValue,
} from 'internal/http/messages';
import { provided, required } from 'internal/optional';
import { is_header_value, parser as createParser } from 'native:http';

/** Of a response, when it began, if something observes that */
const kStartTime = Symbol('kStartTime');

export { IncomingMessage, OutgoingMessage, validateHeaderName, validateHeaderValue };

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

export function ServerResponse(req, options) {
  OutgoingMessage.call(this, options);
  if (req.method === 'HEAD') this._state.hasBody = false;
  this.req = req;
  this.sendDate = true;
  if (req.httpVersionMajor < 1 || req.httpVersionMinor < 1) {
    this.useChunkedEncodingByDefault = hasChunked(req.headers.te ?? '');
    this.shouldKeepAlive = false;
  }
  if (provided('timeline')?.isObserved('http')) this[kStartTime] = performance.now();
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
    this._state.isContinueSent = true;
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
  _finish() {
    if (this[kStartTime] !== undefined) {
      const { req, statusCode, statusMessage } = this;
      provided('timeline').finish('HttpRequest', 'http', this[kStartTime], {
        req: { method: req.method, url: req.url, headers: req.headers },
        res: { statusCode, statusMessage, headers: this.getHeaders() },
      });
    }
    OutgoingMessage.prototype._finish.call(this);
  },
  writeHead(statusCode, reason, headers) {
    const state: OutgoingState = this._state;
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
    if (state.headers !== null) {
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
      all = state.headers;
    }
    if (!is_header_value(this.statusMessage)) {
      throw codedError(TypeError, 'ERR_INVALID_CHAR', 'Invalid character in statusMessage');
    }
    if (code === 204 || code === 304 || (code >= 100 && code <= 199)) state.hasBody = false;
    if (state.expectsContinue && !state.isContinueSent) this.shouldKeepAlive = false;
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
    this.served = server;
    this.peer = socket;
    this.parse = createParser(server.maxHeaderSize);
    this.startedAt = Number(performance.now());
    server._sockets.add(this);
    if (server.timeout) socket.setTimeout(server.timeout);
    socket.on('timeout', this.onTimeout);
    socket.on('error', this.onSocketError);
    socket.on('end', this.onEnd);
    socket.on('close', this.onClose);
    socket.on('drain', onDrain);
    _consume(socket, this.onData);
    socket._httpMessage = null;
    _startReading(socket);
  }

  /** Lets go of the socket. */
  detach() {
    const { peer: socket } = this;
    socket.removeListener('timeout', this.onTimeout);
    socket.removeListener('error', this.onSocketError);
    socket.removeListener('end', this.onEnd);
    socket.removeListener('close', this.onClose);
    socket.removeListener('drain', onDrain);
    _consume(socket, null);
    this.served._sockets.delete(this);
    this.parse = null;
  }

  get isIdle() {
    return this.requests.length === 0 && this.peer._httpMessage === null && this.incoming === null;
  }

  onData = (chunk) => {
    const { served: server } = this;
    if (this.parse === null) return;
    const accepts = server.listenerCount('upgrade') > 0 || server.listenerCount('connect') > 0;
    this.handle(this.parse(chunk, accepts));
  };

  handle(events) {
    for (let i = 0; i < events.length; ) {
      switch (events[i]) {
        case HEAD:
          this.onHead(events, i);
          i += 9;
          break;
        case BODY:
          if (this.incoming !== null && !this.incoming._isDumped && !this.incoming.push(events[i + 1])) {
            _stopReading(this.peer);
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
      if (this.peer.destroyed) return;
    }
  }

  onHead(events, at: number) {
    const { served: server, peer: socket } = this;
    const method = events[at + 1];
    const url = events[at + 2];
    const minor = events[at + 3];
    const rawHeaders = events[at + 4];
    const keepsAlive = events[at + 5];
    const isUpgrade = events[at + 6];
    let hasHost = events[at + 7];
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
    if (server.maxHeadersCount > 0) {
      req.rawHeaders = rawHeaders.slice(0, server.maxHeadersCount * 2);
      hasHost = req.rawHeaders.some((it, i) => i % 2 === 0 && it.toLowerCase() === 'host');
    }
    req.upgrade = isUpgrade || method === 'CONNECT';
    this.incoming = req;
    if (req.upgrade) return;
    this.requests.push(req);

    const res = new server._ServerResponse(req, { highWaterMark: socket.writableHighWaterMark });
    const state: OutgoingState = res._state;
    state.keepAliveTimeout = Number(server.keepAliveTimeout) || 0;
    state.maxRequestsPerSocket = Number(server.maxRequestsPerSocket) || 0;
    res.shouldKeepAlive = res.shouldKeepAlive ? keepsAlive : keepsAlive && minor === 0;
    if (socket._httpMessage) this.waiting.push(res);
    else res.assignSocket(socket);
    state.connection = this;
    res.on('finish', onFinish);
    this.dispatch(req, res, minor, hasHost, events[at + 8]);
  }

  dispatch(req, res, minor, hasHost, hasExpect) {
    const { served: server } = this;
    if (minor === 1) {
      if (server.requireHostHeader && !hasHost) {
        res.writeHead(400, ['Connection', 'close']);
        res.end();
        return;
      }
      this.requestCount++;
      const most = server.maxRequestsPerSocket;
      if (typeof most === 'number' && most > 0) {
        res.maxRequestsOnConnectionReached = most <= this.requestCount;
        if (most < this.requestCount) {
          server.emit('dropRequest', req, this.peer);
          res.writeHead(503);
          res.end();
          return;
        }
      }
      // Reading `headers` makes them, which most requests don't need.
      const expect = hasExpect ? req.headers.expect : undefined;
      if (expect !== undefined) {
        if (hasContinue(expect)) {
          res._state.expectsContinue = true;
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
      this.peer.destroy();
      return;
    }
    req.complete = true;
    req.rawTrailers = rawTrailers;
    req.push(null);
    _startReading(this.peer);
  }

  onUpgrade(head) {
    const { served: server, peer: socket } = this;
    const req = this.incoming;
    const event = req.method === 'CONNECT' ? 'connect' : 'upgrade';
    this.detach();
    if (server.listenerCount(event) > 0) {
      socket._readableState.flowing = null;
      server.emit(event, req, socket, head);
    } else socket.destroy();
  }

  onResponseEnd(res) {
    const { served: server, peer: socket } = this;
    const req = this.requests.shift();
    if (req !== undefined && !req._isConsumed) req._dump();
    res.detachSocket(socket);
    process.nextTick(emitClose, res);
    const state: OutgoingState = res._state;
    if (state.isLast) {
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
    const { served: server, peer: socket } = this;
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
    const { served: server, peer: socket } = this;
    socket.removeListener('error', this.onSocketError);
    if (socket.listenerCount('error') === 0) socket.on('error', nop);
    if (server.emit('clientError', error, socket)) return;
    if (socket.writable && !socket._httpMessage?._state.isHeadSent) {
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
    if (!this.served.httpAllowHalfOpen) this.peer.end();
    else if (this.waiting.length > 0) this.waiting.at(-1)._state.isLast = true;
    else if (this.peer._httpMessage) this.peer._httpMessage._state.isLast = true;
    else this.peer.end();
  };

  onClose = () => {
    this.served._sockets.delete(this);
    this.parse = null;
    for (const req of this.requests.splice(0)) req.destroy(connectionReset('aborted'));
    this.incoming = null;
    const response = this.peer._httpMessage;
    if (response) emitClose(response);
  };

  /** Ends the connection if its request takes too long. */
  checkTimeouts(now: number) {
    if (this.startedAt <= 0) return;
    const { headersTimeout, requestTimeout } = this.served;
    const limit = this.isHeadComplete || !(headersTimeout > 0) ? requestTimeout : headersTimeout;
    if (!(limit > 0) || now - this.startedAt < limit) return;
    this.startedAt = 0;
    this.fail(codedError(Error, 'ERR_HTTP_REQUEST_TIMEOUT', 'Request timeout'));
  }
}

/** Not a closure, as one that has the response would keep that until the next collection. */
function onFinish() {
  const state: OutgoingState = this._state;
  const connection: Connection = state.connection;
  connection.onResponseEnd(this);
}

function integerOption(options, name, otherwise) {
  const value = options[name];
  if (value === undefined) return otherwise;
  if (typeof value !== 'number') throw invalidArgumentType(name, 'of type number', value);
  if (!Number.isInteger(value)) throw outOfRange(name, 'an integer', value);
  if (value < 0) throw outOfRange(name, `>= 0 && <= ${Number.MAX_SAFE_INTEGER}`, value);
  return value;
}

/** Makes a server of `net` one of HTTP. `event` is that of a new connection. */
export function _serve(server, options, event) {
  server._IncomingMessage = options.IncomingMessage || IncomingMessage;
  server._ServerResponse = options.ServerResponse || ServerResponse;
  server.maxHeaderSize = integerOption(options, 'maxHeaderSize', maxHeaderSize) || maxHeaderSize;
  server.requestTimeout = integerOption(options, 'requestTimeout', 300_000);
  server.headersTimeout = integerOption(options, 'headersTimeout', Math.min(60_000, server.requestTimeout || 60_000));
  if (server.requestTimeout > 0 && server.headersTimeout > server.requestTimeout) {
    throw outOfRange('headersTimeout', '<= requestTimeout', options.headersTimeout);
  }
  server.keepAliveTimeout = integerOption(options, 'keepAliveTimeout', 5000);
  server.connectionsCheckingInterval = integerOption(options, 'connectionsCheckingInterval', 30_000);
  server.requireHostHeader = options.requireHostHeader ?? true;
  server.joinDuplicateHeaders = options.joinDuplicateHeaders ?? false;
  server.httpAllowHalfOpen = false;
  server.timeout = 0;
  server.maxHeadersCount = null;
  server.maxRequestsPerSocket = 0;
  server._sockets = new Set();
  server.on(event, (socket) => new Connection(server, socket));
  server.on('listening', () => {
    clearInterval(server._checker);
    server._checker = setInterval(() => {
      const now = performance.now();
      for (const each of server._sockets) {
        const connection: Connection = each;
        connection.checkTimeouts(now);
      }
    }, server.connectionsCheckingInterval).unref();
  });
}

export const _serverMembers = {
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
    for (const each of this._sockets) {
      const connection: Connection = each;
      connection.peer.destroy();
    }
  },
  closeIdleConnections() {
    for (const each of this._sockets) {
      const connection: Connection = each;
      if (connection.isIdle) connection.peer.destroy();
    }
  },
};

export function Server(options, listener) {
  if (!(this instanceof Server)) return new Server(options, listener);
  let own = options;
  let onRequest = listener;
  if (typeof options === 'function') [own, onRequest] = [{}, options];
  else if (options == null) own = {};
  else if (typeof options !== 'object') {
    throw invalidArgumentType('options', 'of type object', options);
  }
  NetServer.call(this, {
    allowHalfOpen: true,
    noDelay: own.noDelay ?? true,
    keepAlive: own.keepAlive,
    keepAliveInitialDelay: own.keepAliveInitialDelay,
    highWaterMark: own.highWaterMark,
  });
  _serve(this, own, 'connection');
  if (onRequest) this.on('request', onRequest);
}
inherit(Server, NetServer, _serverMembers);

export function createServer(options, listener) {
  return new Server(options, listener);
}

// The client

const clientPart = (name) =>
  function () {
    return required('httpClient', `http.${name}`);
  };
export const { Agent, ClientRequest, get, globalAgent, request } = provided('httpClient') ?? {
  Agent: clientPart('Agent'),
  ClientRequest: clientPart('ClientRequest'),
  get: clientPart('get'),
  globalAgent: undefined,
  request: clientPart('request'),
};

// These are only there if the program takes them from this module (`OPTIONAL_EXPORTS`).
export const { CloseEvent, MessageEvent, WebSocket } = provided('websocket') ?? {};

/** Parsers aren't kept, as making one is cheap. */
export function setMaxIdleHTTPParsers(count) {
  checkInteger(count, 'max', 1);
}

export default {
  Agent,
  ClientRequest,
  CloseEvent,
  IncomingMessage,
  METHODS,
  MessageEvent,
  OutgoingMessage,
  STATUS_CODES,
  Server,
  ServerResponse,
  WebSocket,
  createServer,
  get,
  get globalAgent() {
    return provided('httpClient')?.agents.http;
  },
  set globalAgent(agent) {
    required('httpClient', 'http.globalAgent').agents.http = agent;
  },
  maxHeaderSize,
  request,
  setMaxIdleHTTPParsers,
  validateHeaderName,
  validateHeaderValue,
};
