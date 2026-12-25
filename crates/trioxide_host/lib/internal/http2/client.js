// The clients of `node:http2`: `connect`, and what opens streams.

import { AsyncResource } from 'async_hooks';
import { addAbortListener } from 'events';
import { connect as connectSocket, isIP } from 'net';
import { AbortError, checkBoolean, checkNumber, invalidArgumentType } from 'internal/errors';
import {
  NghttpError,
  checkOptionalArray,
  checkOptionalObject,
  invalidSession,
  outOfStreams,
  unsupportedProtocol,
  wentAway,
} from 'internal/http2/errors';
import { kAuthority, kProtocol, requestHeaders } from 'internal/http2/headers';
import { Http2Session, kAcceptStream, kAsyncResource, kMostOrigins, kOrigin } from 'internal/http2/session';
import { checkCustomIds } from 'internal/http2/settings';
import {
  Http2Stream,
  checkPriority,
  kHandle,
  kInit,
  kRawHeaders,
  kSentHeaders,
  kSession,
  kState,
  kUpdateTimer,
} from 'internal/http2/stream';
import { provide } from 'internal/optional';
import { connect as connectSecurely } from 'internal/tls/client';
import { deprecate } from 'internal/util/deprecate';

const STREAM_ID_NOT_AVAILABLE = -509;

/** The methods of requests that have no body, unless the program says so. */
const WITHOUT_BODY = new Set(['DELETE', 'GET', 'HEAD']);

const warnOfWeight = deprecate(
  () => {},
  'Priority signaling has been deprecated as of RFC 9113.',
  'DEP0194',
);

class ClientHttp2Stream extends Http2Stream {
  constructor(session, handle) {
    super(session, {});
    this[kState].areHeadersSent = true;
    if (handle !== undefined) this[kInit](handle);
    this.on('headers', (headers) => {
      if (headers[':status'] === 100) this.emit('continue');
    });
  }
}

/** Opens a stream, once the session can. */
function open(stream, headers, options) {
  const session = stream[kSession];
  if (session === undefined || session.destroyed) return;
  if (session.closed) {
    stream.destroy(wentAway());
    return;
  }
  const handle = session[kHandle].request(headers, options.endStream, Boolean(options.waitForTrailers));
  if (typeof handle !== 'number') stream[kInit](handle);
  else if (handle === STREAM_ID_NOT_AVAILABLE) stream.destroy(outOfStreams());
  else session.destroy(new NghttpError(handle));
}

class ClientHttp2Session extends Http2Session {
  #waiting = null;

  constructor(options, socket) {
    super(false, options, socket);
  }

  /** A stream that the server promised. */
  [kAcceptStream](handle, headers, isEnd) {
    const stream = new ClientHttp2Stream(this, handle);
    if (isEnd) stream.push(null);
    stream.end();
    return stream;
  }

  request(given, options) {
    if (this.destroyed) throw invalidSession();
    if (this.closed) throw wentAway();
    this[kUpdateTimer]();
    if (given !== undefined && (given === null || typeof given !== 'object')) {
      throw invalidArgumentType('headers', 'an instance of Array or Object', given);
    }
    const { headers, text, origin, method } = requestHeaders(given, this);
    checkOptionalObject(options, 'options');
    const own = { ...options };
    if (own.weight !== undefined) warnOfWeight();
    checkPriority(own);
    own.endStream ??= WITHOUT_BODY.has(method);
    checkBoolean(own.endStream, 'options.endStream');

    const stream = new ClientHttp2Stream(this);
    stream[Array.isArray(given) ? kRawHeaders : kSentHeaders] = headers;
    stream[kOrigin] = origin;
    const resource = new AsyncResource('PendingRequest');
    stream[kAsyncResource] = resource;
    if (own.endStream) stream.end();
    if (own.waitForTrailers) stream[kState].hasTrailers = true;

    const { signal } = own;
    if (signal) {
      const listening = addAbortListener(signal, () => {
        stream.destroy(new AbortError(undefined, { cause: signal.reason }));
      });
      stream.once('close', () => listening[Symbol.dispose]());
    }

    const begin = () => resource.runInAsyncScope(open, undefined, stream, text, own);
    if (!this.connecting) begin();
    else if (this.#waiting !== null) this.#waiting.push(begin);
    else {
      this.#waiting = [begin];
      this.once('connect', () => {
        for (const next of this.#waiting) next();
        this.#waiting = null;
      });
    }
    return stream;
  }
}

function connect(given, ...args) {
  const [givenOptions, listener] = typeof args[0] === 'function' ? [undefined, args[0]] : args;
  checkOptionalObject(givenOptions, 'options');
  const options = { ...givenOptions };
  const mostOrigins = options.maxOriginSetSize ?? 128;
  checkNumber(mostOrigins, 'options.maxOriginSetSize');
  checkOptionalArray(options.remoteCustomSettings, 'options.remoteCustomSettings');
  if (options.remoteCustomSettings) {
    options.remoteCustomSettings = [...options.remoteCustomSettings];
    checkCustomIds(options.remoteCustomSettings);
  }

  const authority = typeof given === 'string' ? new URL(given) : given;
  checkOptionalObject(authority, 'authority', 'of type string or an instance of URL or Object');
  const protocol = authority.protocol || options.protocol || 'https:';
  const port = `${authority.port === '' ? { 'http:': 80 }[authority.protocol] ?? 443 : authority.port}`;
  const host = (authority.hostname || authority.host || 'localhost').replace(/^\[(.*)\]$/, '$1');

  let socket;
  if (typeof options.createConnection === 'function') socket = options.createConnection(authority, options);
  else if (protocol === 'http:') socket = connectSocket({ port, host, ...options });
  else if (protocol === 'https:') {
    const own = { ...options, ALPNProtocols: ['h2'] };
    if (!own.servername && isIP(host) === 0) own.servername = host;
    socket = connectSecurely(port, host, own);
  } else throw unsupportedProtocol(protocol);

  const session = new ClientHttp2Session(options, socket);
  session[kAuthority] = `${options.servername || host}:${port}`;
  session[kProtocol] = protocol;
  session[kMostOrigins] = mostOrigins;
  if (typeof listener === 'function') session.once('connect', listener);
  return session;
}

Object.defineProperty(connect, Symbol.for('nodejs.util.promisify.custom'), {
  value: {
    connect(authority, options) {
      return new Promise((resolve, reject) => {
        const session = connect(authority, options, () => {
          session.removeListener('error', reject);
          resolve(session);
        });
        session.once('error', reject);
      });
    },
  }.connect,
});

provide('http2Client', { connect });
