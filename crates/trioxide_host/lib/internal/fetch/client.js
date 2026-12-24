// The part of fetch that talks HTTP/1.1. Like undici it keeps connections for the next request.

import { systemError } from 'internal/errors';
import { is_header_value, response_parser } from 'native:http';
import {
  close,
  connect,
  ip_version,
  keep_alive,
  local_address,
  lookup,
  no_delay,
  peer_address,
  read_start,
  read_stop,
  reference,
  write,
} from 'native:tcp';
import { client as secure } from 'native:tls';

const { clearTimeout, setImmediate, setTimeout } = globalThis;

const CONNECT_TIMEOUT = 10_000;
// How long one of a host's addresses gets before the next is tried.
const ATTEMPT_TIMEOUT = 250;
const HEADERS_TIMEOUT = 300_000;
const BODY_TIMEOUT = 300_000;
const IDLE_TIMEOUT = 4_000;
const MAX_IDLE_TIMEOUT = 600_000;
/** How much of a body waits here for the program at most, about. */
const BUFFERED = 64 * 1024;
/** How much of a body that nobody wants is read, so that the connection can be used again. */
const DISCARDED = 128 * 1024;

const PAYLOAD_METHODS = ['PUT', 'POST', 'PATCH', 'QUERY', 'PROPFIND', 'PROPPATCH'];

// The kinds of events of the parser.
const HEAD = 0;
const BODY = 1;
const END = 2;

const MESSAGES = {
  ConnectTimeoutError: ['UND_ERR_CONNECT_TIMEOUT', 'Connect Timeout Error'],
  HeadersTimeoutError: ['UND_ERR_HEADERS_TIMEOUT', 'Headers Timeout Error'],
  HeadersOverflowError: ['UND_ERR_HEADERS_OVERFLOW', 'Headers Overflow Error'],
  BodyTimeoutError: ['UND_ERR_BODY_TIMEOUT', 'Body Timeout Error'],
  HTTPParserError: [undefined, ''],
  InvalidArgumentError: ['UND_ERR_INVALID_ARG', 'Invalid Argument Error'],
  NotSupportedError: ['UND_ERR_NOT_SUPPORTED', 'Not supported error'],
  RequestContentLengthMismatchError: [
    'UND_ERR_REQ_CONTENT_LENGTH_MISMATCH', 'Request body length does not match content-length header',
  ],
  ResponseContentLengthMismatchError: [
    'UND_ERR_RES_CONTENT_LENGTH_MISMATCH', 'Response body length does not match content-length header',
  ],
  SocketError: ['UND_ERR_SOCKET', 'Socket error'],
};

/** One of undici's errors. */
function clientError(name, message = undefined, code = undefined) {
  const [ownCode, ownMessage] = MESSAGES[name];
  const error = new Error(message ?? ownMessage);
  error.name = name;
  error.code = code ?? ownCode;
  Object.defineProperty(error, 'stack', {
    value: error.stack.replace(/^Error/, name),
    configurable: true,
    writable: true,
  });
  return error;
}

function connectTimeout(attempted) {
  return clientError(
    'ConnectTimeoutError',
    `Connect Timeout Error (attempted ${attempted}, timeout: ${CONNECT_TIMEOUT}ms)`,
  );
}

function tlsError(code, message) {
  const error = Object.assign(new Error(message), { code });
  if (code.startsWith('ERR_SSL_')) Object.assign(error, { library: 'SSL routines', reason: message });
  return error;
}

/** Calls `done` with an error or `undefined`, and the socket. Returns a function that gives up. */
function open(host, port, done) {
  let isDone = false;
  let timer;
  const tried = [];
  const finish = (error, handle) => {
    if (isDone) {
      if (handle !== undefined) close(handle);
      return;
    }
    isDone = true;
    clearTimeout(timer);
    clearTimeout(deadline);
    done(error, handle);
  };
  const deadline = setTimeout(() => {
    const attempted = tried.length > 1
      ? `addresses: ${tried.map((address) => `${address}:${port}`).join(', ')}`
      : `address: ${host}:${port}`;
    finish(connectTimeout(attempted));
  }, CONNECT_TIMEOUT);

  const errors = [];
  const attempt = ([address, ...others]) => {
    tried.push(address);
    let isCurrent = true;
    const fail = (failure) => {
      if (!isCurrent || isDone) return;
      isCurrent = false;
      clearTimeout(timer);
      errors.push(systemError(failure, 'connect', address, port));
      if (others.length > 0) attempt(others);
      else finish(errors.length === 1 ? errors[0] : combined(errors));
    };
    if (others.length > 0) timer = setTimeout(() => fail(['ETIMEDOUT', -110]), ATTEMPT_TIMEOUT);
    connect(address, port, (failure, handle) => {
      if (failure !== undefined) fail(failure);
      else if (isCurrent) finish(undefined, handle);
      else close(handle);
    });
  };
  if (ip_version(host)) {
    attempt([host]);
  } else {
    lookup(host, (addresses) => {
      if (isDone) return;
      if (addresses !== undefined) {
        attempt(alternating(addresses));
        return;
      }
      const error = systemError(['ENOTFOUND', -3008], 'getaddrinfo');
      error.message += ` ${host}`;
      finish(Object.assign(error, { hostname: host }));
    });
  }
  return () => {
    isDone = true;
    clearTimeout(timer);
    clearTimeout(deadline);
  };
}

/** Addresses of both versions in turn, so that a network without one of them is no problem. */
function alternating(addresses) {
  const first = ip_version(addresses[0]);
  const same = addresses.filter((address) => ip_version(address) === first);
  const others = addresses.filter((address) => ip_version(address) !== first);
  return same.flatMap((address, index) => [address, ...others.slice(index, index + 1)])
    .concat(others.slice(same.length));
}

function combined(errors) {
  return Object.assign(new AggregateError(errors), { code: errors[0].code });
}

/** The body of a response, as it arrives. */
class Incoming {
  #connection;
  #chunks = [];
  #size = 0;
  #isEnded = false;
  #error;
  #waiting;
  #isDiscarded = false;

  constructor(connection) {
    this.#connection = connection;
  }

  /** Whether there is room for more. */
  push(chunk) {
    this.#size += chunk.byteLength;
    if (this.#isDiscarded) {
      if (this.#size > DISCARDED) this.#connection.close();
      return true;
    }
    this.#chunks.push(chunk);
    this.#wake();
    return this.#size < BUFFERED;
  }

  end() {
    this.#isEnded = true;
    this.#wake();
  }

  fail(error) {
    if (this.#isEnded) return;
    this.#error = error;
    this.#isEnded = true;
    this.#wake();
  }

  #wake() {
    this.#waiting?.();
    this.#waiting = undefined;
  }

  /** The next bytes, or `undefined` at the end. */
  async next() {
    while (this.#chunks.length === 0) {
      if (this.#error !== undefined) throw this.#error;
      if (this.#isEnded) return undefined;
      await new Promise((resolve) => {
        this.#waiting = resolve;
      });
    }
    const chunk = this.#chunks.shift();
    this.#size -= chunk.byteLength;
    if (!this.#isEnded && this.#size < BUFFERED) this.#connection.resume();
    return chunk;
  }

  discard() {
    this.#isDiscarded = true;
    this.#chunks = [];
    if (!this.#isEnded) this.#connection.resume();
  }
}

/** By origin, its connections. */
const pools = new Map();

class Connection {
  #origin;
  #handle;
  #names;
  #parse;
  /** Encrypts and decrypts what goes over the socket, for `https:`. */
  #filter;
  #isSecure = false;
  #exchange;
  #timer;
  #keepAlive;
  #isWriting = false;
  /** Whether it ends with the response. */
  #isLast = false;
  /** Whether the program has to take what arrived first. */
  #isPaused = false;
  #isReused = false;
  isIdle = false;
  isClosed = false;
  bytesWritten = 0;
  bytesRead = 0;

  constructor(origin, exchange) {
    this.#origin = origin;
    this.#exchange = exchange;
  }

  /** Starts to connect. Returns a function that gives up. */
  open(host, port, isEncrypted) {
    return open(host, port, (error, handle) => {
      if (error !== undefined) {
        this.#fail(error);
        return;
      }
      this.#handle = handle;
      const [localAddress, localPort] = local_address(handle) ?? [];
      const [remoteAddress, remotePort, remoteFamily] = peer_address(handle) ?? [];
      this.#names = { localAddress, localPort, remoteAddress, remotePort, remoteFamily };
      no_delay(handle, true);
      keep_alive(handle, true, 60);
      this.#parse = response_parser();
      this.resume();
      if (!isEncrypted) {
        this.#start();
        return;
      }
      this.#filter = secure(host);
      this.#setTimer(CONNECT_TIMEOUT, () => {
        this.#fail(connectTimeout(`address: ${host}:${port}`));
      });
      this.#decrypt(undefined);
    });
  }

  /** What arrived for the program. Starts the exchange once the connection is secure. */
  #decrypt(data) {
    const [output, plain, isSecure, code, message] = this.#filter(data);
    if (output !== undefined) this.#send([output, undefined]);
    if (code !== undefined) {
      this.#fail(tlsError(code, message));
      return undefined;
    }
    if (isSecure && !this.#isSecure) {
      this.#isSecure = true;
      this.#start();
    }
    return plain;
  }

  /** Uses the connection for another request, if the server hasn't closed it by then. */
  take(exchange) {
    this.isIdle = false;
    this.#isReused = true;
    this.#exchange = exchange;
    clearTimeout(this.#timer);
    reference(this.#handle, true);
    // As in undici: if the server closed it, the event loop knows by then.
    setImmediate(() => {
      if (this.#exchange !== exchange) return;
      if (this.isClosed) exchange.send();
      else this.#start();
    });
  }

  #setTimer(delay, action) {
    clearTimeout(this.#timer);
    this.#timer = setTimeout(action, delay);
  }

  async #start() {
    const exchange = this.#exchange;
    exchange.isStarted = true;
    exchange.onStart();
    const { head, length, expectsPayload, body, isReset } = exchange;
    this.#keepAlive = IDLE_TIMEOUT;
    this.#isLast = isReset;
    this.#setTimer(HEADERS_TIMEOUT, () => {
      if (!this.#isWriting) this.#fail(clientError('HeadersTimeoutError'));
    });
    if (body === null) {
      this.#write(`${head}${expectsPayload && length === 0 ? 'content-length: 0\r\n' : ''}\r\n`);
      return;
    }
    this.#isWriting = true;
    try {
      await this.#writeBody(exchange, body);
    } catch (error) {
      exchange.abort(error);
    }
    if (this.#exchange === exchange) {
      this.#isWriting = false;
      this.#timer?.refresh();
    }
  }

  async #writeBody(exchange, body) {
    const { head, length, expectsPayload } = exchange;
    let written = 0;
    for await (const chunk of body) {
      if (this.isClosed || this.#exchange !== exchange) return;
      const size = typeof chunk === 'string' ? new TextEncoder().encode(chunk).length : chunk.byteLength;
      if (size === undefined) throw new TypeError('Received non-Uint8Array chunk');
      if (size === 0) continue;
      if (length !== null && written + size > length) throw clientError('RequestContentLengthMismatchError');
      let before = '';
      if (written === 0) {
        // Other servers might not expect a body, and take it for the next request.
        if (!expectsPayload) this.#isLast = true;
        before = `${head}${length === null ? 'transfer-encoding: chunked\r\n' : `content-length: ${length}\r\n\r\n`}`;
      }
      if (length === null) before += `\r\n${size.toString(16)}\r\n`;
      written += size;
      await this.#write(before, chunk);
    }
    if (this.isClosed || this.#exchange !== exchange) return;
    if (written === 0) this.#write(`${head}${expectsPayload ? 'content-length: 0\r\n' : ''}\r\n`);
    else if (length === null) this.#write('\r\n0\r\n\r\n');
    if (length !== null && written !== length) throw clientError('RequestContentLengthMismatchError');
  }

  /** Writes text and bytes. Returns a promise if the socket can't take them now. */
  #write(text, chunk = undefined) {
    const data = [text, 'latin1'];
    if (chunk !== undefined) data.push(chunk, 'utf8');
    this.bytesWritten += text.length + (chunk?.byteLength ?? chunk?.length ?? 0);
    return this.#send(this.#filter === undefined ? data : [this.#filter(undefined, data)[0], undefined]);
  }

  #send(data) {
    const { promise, resolve } = Promise.withResolvers();
    const isDone = write(this.#handle, data, (failure) => {
      if (failure !== undefined && !this.isClosed) this.#fail(systemError(failure, 'write'));
      resolve();
    });
    return isDone ? undefined : promise;
  }

  resume() {
    if (this.isClosed) return;
    if (this.#isPaused) this.#timer.refresh();
    this.#isPaused = false;
    read_start(this.#handle, (data) => {
      if (this.isClosed) return;
      if (data === undefined) this.#end();
      else if (Array.isArray(data)) this.#fail(systemError(data, 'read'));
      else if (this.#filter === undefined) this.#read(data);
      else {
        const plain = this.#decrypt(data);
        if (plain !== undefined && !this.isClosed) this.#read(plain);
      }
    });
  }

  #read(data) {
    this.bytesRead += data.byteLength;
    if (this.#exchange === undefined || !this.#exchange.isStarted) {
      this.#fail(this.#socketError('bad response'));
      return;
    }
    if (this.#exchange.incoming !== undefined) this.#timer.refresh();
    if (!this.#handleEvents(this.#parse(data, this.#exchange.isHead)) && !this.isClosed) {
      this.#isPaused = true;
      read_stop(this.#handle);
    }
  }

  #end() {
    const exchange = this.#exchange;
    if (this.#filter !== undefined && !this.#isSecure) {
      const message = 'Client network socket disconnected before secure TLS connection was established';
      this.#fail(Object.assign(new Error(message), { code: 'ECONNRESET' }));
      return;
    }
    if (this.#isLast && exchange?.incoming !== undefined) {
      this.#handleEvents(this.#parse(undefined, exchange.isHead));
      if (this.isClosed) return;
    }
    this.#fail(this.#socketError('other side closed'));
  }

  /** Whether there is room for more. */
  #handleEvents(events) {
    let hasRoom = true;
    let at = 0;
    while (at < events.length && !this.isClosed) {
      const kind = events[at];
      if (kind === HEAD) {
        this.#onHead(events[at + 1], events[at + 2], events[at + 3], events[at + 4]);
        at += 5;
      } else if (kind === BODY) {
        hasRoom = this.#exchange.incoming.push(events[at + 1]);
        at += 2;
      } else if (kind === END) {
        this.#finish();
        at += 2;
      } else {
        this.#fail(parserError(events[at + 1], events[at + 2]));
        return true;
      }
    }
    return hasRoom;
  }

  #onHead(status, statusText, headers, staysOpen) {
    if (status === 100) {
      this.#fail(this.#socketError('bad response'));
      return;
    }
    if (status === 101) {
      this.#fail(this.#socketError('bad upgrade'));
      return;
    }
    this.#timer.refresh();
    if (status < 200) return;
    if (!staysOpen) this.#isLast = true;
    for (let i = 0; i < headers.length; i += 2) {
      if (headers[i].toLowerCase() !== 'keep-alive') continue;
      const seconds = /timeout=(\d+)/.exec(headers[i + 1]);
      if (seconds === null) continue;
      this.#keepAlive = Math.min(Number(seconds[1]) * 1000 - 1000, MAX_IDLE_TIMEOUT);
      if (this.#keepAlive <= 0) this.#isLast = true;
    }
    this.#setTimer(BODY_TIMEOUT, () => {
      if (!this.#isPaused) this.#fail(clientError('BodyTimeoutError'));
    });
    const exchange = this.#exchange;
    exchange.incoming = new Incoming(this);
    exchange.resolve({ status, statusText, headers, body: exchange.incoming });
  }

  /** The response is complete. */
  #finish() {
    this.#exchange.incoming.end();
    this.#exchange = undefined;
    if (this.#isWriting || this.#isLast) {
      this.close();
      return;
    }
    clearTimeout(this.#timer);
    setImmediate(() => {
      if (this.isClosed) return;
      this.isIdle = true;
      reference(this.#handle, false);
      this.#setTimer(this.#keepAlive, () => this.close());
      this.#timer.unref();
      this.resume();
    });
  }

  #socketError(message) {
    const { bytesWritten, bytesRead } = this;
    const error = clientError('SocketError', message);
    error.socket = { ...this.#names, timeout: undefined, bytesWritten, bytesRead };
    return error;
  }

  #fail(error) {
    const exchange = this.#exchange;
    // Its request wasn't sent yet: `take` sends it over another one.
    const isUnsent = exchange !== undefined && this.#isReused && !exchange.isStarted;
    this.close();
    if (isUnsent) return;
    this.#exchange = undefined;
    exchange?.fail(error);
  }

  /** Closes the connection if it is an exchange's. */
  drop(exchange) {
    if (this.#exchange !== exchange) return;
    this.#exchange = undefined;
    this.close();
  }

  close() {
    if (this.isClosed) return;
    this.isClosed = true;
    this.isIdle = false;
    clearTimeout(this.#timer);
    if (this.#handle !== undefined) close(this.#handle, () => {});
    const pool = pools.get(this.#origin);
    pool.delete(this);
    if (pool.size === 0) pools.delete(this.#origin);
  }
}

function parserError(code, message) {
  if (code === 'HPE_HEADER_OVERFLOW') return clientError('HeadersOverflowError');
  if (!code.startsWith('HPE_')) return clientError('ResponseContentLengthMismatchError');
  return clientError('HTTPParserError', `Response does not match the HTTP/1.1 protocol (${message})`, code);
}

/** A request and its response. */
class Exchange {
  #url;
  #connection;
  #giveUp;
  #isOver = false;
  isStarted = false;
  incoming;

  constructor({ url, method, headers, body, onStart }) {
    this.onStart = onStart;
    this.#url = url;
    this.isHead = method === 'HEAD';
    this.body = body;
    this.expectsPayload = PAYLOAD_METHODS.includes(method);
    const { lines, length, isReset } = readHeaders(headers);
    this.length = length;
    this.isReset = isReset || this.isHead;
    this.head = `${method} ${url.pathname}${url.search} HTTP/1.1\r\nhost: ${url.host}\r\n`
      + `connection: ${this.isReset ? 'close' : 'keep-alive'}\r\n${lines}`;
    this.response = new Promise((resolve, reject) => {
      this.resolve = resolve;
      this.reject = reject;
    });
  }

  send() {
    const { origin, protocol, hostname, port } = this.#url;
    let pool = pools.get(origin);
    if (pool === undefined) {
      pool = new Set();
      pools.set(origin, pool);
    }
    for (const connection of pool) {
      if (connection.isIdle) {
        this.#connection = connection;
        connection.take(this);
        return;
      }
    }
    this.#connection = new Connection(origin, this);
    pool.add(this.#connection);
    const isEncrypted = protocol === 'https:';
    const number = Number(port || (isEncrypted ? 443 : 80));
    this.#giveUp = this.#connection.open(hostname.replace(/^\[|\]$/g, ''), number, isEncrypted);
  }

  /** The connection broke. */
  fail(error) {
    if (this.#isOver) return;
    this.#isOver = true;
    this.reject(error);
    this.incoming?.fail(error);
  }

  abort(error) {
    if (this.#isOver) return;
    this.fail(error);
    this.#giveUp?.();
    this.#connection.drop(this);
  }
}

/** The headers as they are sent, without those that the client decides on itself. */
function readHeaders(headers) {
  let lines = '';
  let length = null;
  let isReset = false;
  for (const [name, value] of headers) {
    const invalid = () => clientError('InvalidArgumentError', `invalid ${name} header`);
    if (!is_header_value(value)) throw invalid();
    const lower = name.toLowerCase();
    if (lower === 'content-length') {
      length = parseInt(value, 10);
      if (!Number.isFinite(length)) throw clientError('InvalidArgumentError', 'invalid content-length header');
    } else if (['transfer-encoding', 'keep-alive', 'upgrade'].includes(lower)) {
      throw clientError('InvalidArgumentError', `invalid ${lower} header`);
    } else if (lower === 'connection') {
      const kind = value.toLowerCase();
      if (kind !== 'close' && kind !== 'keep-alive') {
        throw clientError('InvalidArgumentError', 'invalid connection header');
      }
      if (kind === 'close') isReset = true;
    } else if (lower === 'expect') {
      throw clientError('NotSupportedError', 'expect header not supported');
    } else {
      lines += `${name}: ${value}\r\n`;
    }
  }
  return { lines, length, isReset };
}

/**
 * Sends `{ url, method, headers, body, onStart }`, where the headers are names and values, the body
 * is an asynchronous iterable or `null` and `onStart` is called once there's a connection. Returns
 * `{ response, abort }`: a promise for `{ status, statusText, headers, body }`, whose headers are
 * names and values in turn, and a function that gives up with an error.
 */
export function send(request) {
  const exchange = new Exchange(request);
  exchange.send();
  return { response: exchange.response, abort: (error) => exchange.abort(error) };
}
