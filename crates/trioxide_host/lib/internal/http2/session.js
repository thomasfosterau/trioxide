// `Http2Session`: one side of a connection, and what both sides do with what happens on it.

import { EventEmitter, captureRejectionSymbol } from 'events';
import { checkFunction, checkInteger, checkNumber, codedError, invalidArgumentType, outOfRange } from 'internal/errors';
import {
  checkOptionalObject,
  invalidSession,
  pingCancelled,
  pingLength,
  sessionError,
  socketBound,
  socketManipulation,
  socketUnbound,
  streamCancelled,
  tooManyOrigins,
  tooManySettings,
} from 'internal/http2/errors';
import { SessionHandle } from 'internal/http2/handles';
import { headersObject } from 'internal/http2/headers';
import { checkSettings, pairsOf, settingsFrom } from 'internal/http2/settings';
import {
  CANCEL,
  INTERNAL_ERROR,
  NO_ERROR,
  REFUSED_STREAM,
  kHandle,
  kId,
  kIsServer,
  kMaybeDestroy,
  kProxySocket,
  kState,
  kUpdateTimer,
  onStreamClose,
  onStreamData,
  onStreamEnd,
  onStreamTrailers,
  refreshTimer,
  setInactivityTimeout,
  shown,
} from 'internal/http2/stream';

const { setImmediate } = globalThis;

export const kAcceptStream = Symbol('kAcceptStream');
export const kAsyncResource = Symbol('kAsyncResource');
export const kMostOrigins = Symbol('kMostOrigins');
export const kOrigin = Symbol('kOrigin');
export const kSocket = Symbol('kSocket');
const kAlpnProtocol = Symbol('kAlpnProtocol');
const kEncrypted = Symbol('kEncrypted');
const kLocalSettings = Symbol('kLocalSettings');
const kOptions = Symbol('kOptions');
const kRemoteSettings = Symbol('kRemoteSettings');

const UINT32 = 2 ** 32 - 1;
const END_STREAM = 1;
const MISDIRECTED_REQUEST = 421;
// What headers can be, as `Category` in `trioxide_host::http2` has it
const RESPONSE = 1;
const PUSH_RESPONSE = 2;

/** The session of each socket. */
const sessions = new WeakMap();

// What happens on a connection, as `SessionHandle` tells it

/** Whether a session is still there to know of something. */
function isAlive(session) {
  if (session.destroyed) return false;
  session[kUpdateTimer]();
  return true;
}

function emitStream(session, stream, headers, flags, list) {
  if (session[kSocket]?.destroyed) {
    // Nobody could answer any more.
    stream.on('error', () => {});
    stream.destroy();
  } else session.emit('stream', stream, headers, flags, list);
}

function eventOf(category, status, isEnd) {
  const isInformation = status !== undefined && status >= 100 && status < 200;
  if (category === RESPONSE) return !isEnd && isInformation ? 'headers' : 'response';
  if (category === PUSH_RESPONSE) return 'push';
  if (status !== undefined && status >= 200) return 'response';
  return isEnd ? 'trailers' : 'headers';
}

const events = {
  headers(session, handle, category, flags, list, sensitive) {
    if (!isAlive(session)) return;
    const isEnd = (flags & END_STREAM) !== 0;
    const headers = headersObject(list, sensitive);
    let stream = session[kState].streams.get(handle.id);
    if (stream === undefined) {
      if (session.closed) {
        handle.reset(REFUSED_STREAM);
        handle.destroy();
        return;
      }
      stream = session[kAcceptStream](handle, headers, isEnd);
      if (isEnd) stream[kState].endAfterHeaders = true;
      process.nextTick(emitStream, session, stream, headers, flags, list);
    } else {
      const status = headers[':status'];
      const event = eventOf(category, status, isEnd);
      if (status === MISDIRECTED_REQUEST) originsOf(session).delete(stream[kOrigin]);
      const emit = () => stream.emit(event, headers, flags, list);
      const resource = stream[kAsyncResource];
      if (resource) resource.runInAsyncScope(process.nextTick, null, emit);
      else process.nextTick(emit);
    }
    if (isEnd) stream.push(null);
  },
  data: onStreamData,
  end: onStreamEnd,
  trailers: onStreamTrailers,
  close: onStreamClose,
  settings(session) {
    if (!isAlive(session)) return;
    session[kRemoteSettings] = undefined;
    if (session.listenerCount('remoteSettings') > 0) session.emit('remoteSettings', session.remoteSettings);
  },
  ping(session, payload) {
    if (isAlive(session)) session.emit('ping', payload);
  },
  frameError(session, id, type, code) {
    if (session.destroyed) return;
    const stream = session[kState].streams.get(id);
    const emitter = stream ?? session;
    emitter[kUpdateTimer]();
    emitter.emit('frameError', type, code, id);
    setImmediate(() => {
      stream?.close(code);
      session.close();
    });
  },
  goaway(session, code, last, data) {
    if (session.destroyed) return;
    session[kState].goawayCode = code;
    session[kState].goawayLastStreamID = last;
    session.emit('goaway', code, last, data);
    if (code === NO_ERROR) session.close();
    else session.destroy(sessionError(code), NO_ERROR);
  },
  altsvc(session, id, origin, value) {
    if (isAlive(session)) session.emit('altsvc', value, origin, id);
  },
  origin(session, origins) {
    if (!isAlive(session) || !session.encrypted) return;
    const known = originsOf(session);
    for (const origin of origins) {
      if (known.size >= session[kMostOrigins]) {
        session.destroy(tooManyOrigins(session[kMostOrigins]));
        return;
      }
      known.add(origin);
    }
    session.emit('origin', origins);
  },
  error(session, error) {
    session.destroy(error);
  },
  idle(session) {
    session[kMaybeDestroy]();
  },
};

/** The origins that the other side may answer for. */
function originsOf(session) {
  const state = session[kState];
  if (state.origins === undefined) {
    const { remoteAddress, remoteFamily, remotePort, servername } = session[kSocket];
    let host = servername;
    if (host === null || host === false) host = remoteFamily === 'IPv6' ? `[${remoteAddress}]` : remoteAddress;
    const port = remotePort == null ? '' : `:${remotePort}`;
    state.origins = new Set([new URL(`https://${host}${port}`).origin]);
  }
  return state.origins;
}

// The connection

/** What programs may not do with the socket of a session. */
const FORBIDDEN = new Set([
  'destroy', 'emit', 'end', 'pause', 'read', 'resume', 'write', 'setEncoding', 'setKeepAlive', 'setNoDelay',
]);
const OWN = new Set(['setTimeout', 'ref', 'unref']);

function socketOf(session) {
  if (session[kSocket] === undefined) throw socketUnbound();
  return session[kSocket];
}

const socketTraps = {
  get(session, name) {
    if (OWN.has(name)) return session[name].bind(session);
    if (FORBIDDEN.has(name)) throw socketManipulation();
    const socket = socketOf(session);
    const value = socket[name];
    return typeof value === 'function' ? value.bind(socket) : value;
  },
  getPrototypeOf(session) {
    return Reflect.getPrototypeOf(socketOf(session));
  },
  set(session, name, value) {
    if (OWN.has(name)) session[name] = value;
    else if (FORBIDDEN.has(name)) throw socketManipulation();
    else socketOf(session)[name] = value;
    return true;
  },
};

function onSocketError(error) {
  const session = sessions.get(this);
  if (session === undefined) return;
  // The other side may go away without waiting for this one.
  if (error.code === 'ECONNRESET' && session[kState].goawayCode !== null) session.destroy();
  else session.destroy(error);
}

function onSocketClose() {
  const session = sessions.get(this);
  if (session === undefined) return;
  const error = session.connecting ? codedError(Error, 'ERR_SOCKET_CLOSED', 'Socket is closed') : null;
  const { pendingStreams, streams } = session[kState];
  const handle = session[kHandle];
  for (const stream of [...pendingStreams]) stream.close(CANCEL);
  // Streams that have everything stay readable if the session was only waiting for them.
  const isOver = error === null && session.closed && handle !== undefined && !handle.hasPending();
  const isDone = (stream) => stream.closed && stream._readableState.ended && stream.writableLength === 0;
  const detached = isOver ? [...streams.values()].filter(isDone) : [];
  for (const stream of detached) streams.delete(stream[kId]);
  for (const stream of [...streams.values()]) stream.close(CANCEL);
  session.close();
  closeSession(session, NO_ERROR, error);
  for (const stream of detached) {
    const own = stream[kHandle];
    stream[kHandle] = undefined;
    own?.destroy();
  }
}

/** Starts the protocol, once there is a connection. */
function start(session, socket, options) {
  if (session.destroyed) {
    process.nextTick(() => session.emit('connect', session, socket));
    return;
  }
  session[kState].isReady = true;
  session[kHandle] = new SessionHandle(session, session[kIsServer], socket, events, options);
  session[kEncrypted] = Boolean(socket.encrypted);
  session[kAlpnProtocol] = socket.encrypted ? socket.alpnProtocol : 'h2c';
  session.settings(typeof options.settings === 'object' ? options.settings : {});
  if (session[kIsServer] && Array.isArray(options.origins)) session.origin(...options.origins);
  process.nextTick(() => session.emit('connect', session, socket));
}

function emitClose(session, error) {
  if (error) session.emit('error', error);
  session.emit('close');
}

function finishClose(session, error) {
  const socket = session[kSocket];
  session[kProxySocket] = undefined;
  session[kSocket] = undefined;
  session[kHandle] = undefined;
  sessions.delete(socket);
  if (socket.destroyed) {
    process.nextTick(emitClose, session, error);
    return;
  }
  socket.on('close', () => emitClose(session, error));
  // Finds out when the other side closes the connection.
  if (session.closed) socket.resume();
  socket.end(() => {
    if (!session.closed) setImmediate(() => socket.destroy(error));
  });
}

function closeSession(session, code, error) {
  const state = session[kState];
  session.setTimeout(0);
  state.isDestroyed = true;
  state.destroyCode = code;
  session.removeAllListeners('timeout');
  if (state.pendingStreams.size > 0 || state.streams.size > 0) {
    const cancelled = streamCancelled(error);
    for (const stream of [...state.pendingStreams]) stream.destroy(cancelled);
    for (const stream of [...state.streams.values()]) stream.destroy(error);
  }
  const handle = session[kHandle];
  if (handle === undefined) finishClose(session, error);
  else handle.destroy(code, session[kSocket].destroyed, () => finishClose(session, error));
}

export class Http2Session extends EventEmitter {
  constructor(isServer, options, socket) {
    super();
    if (sessions.has(socket)) throw socketBound();
    sessions.set(socket, this);
    socket.on('error', onSocketError);
    socket.on('close', onSocketClose);
    this[kState] = {
      destroyCode: NO_ERROR,
      isReady: false,
      isClosed: false,
      isDestroyed: false,
      goawayCode: null,
      goawayLastStreamID: null,
      streams: new Map(),
      pendingStreams: new Set(),
      pendingAcks: 0,
      writeQueueSize: 0,
      origins: undefined,
    };
    this[kEncrypted] = undefined;
    this[kAlpnProtocol] = undefined;
    this[kIsServer] = isServer;
    this[kProxySocket] = null;
    this[kSocket] = socket;
    this[kHandle] = undefined;
    this[kOptions] = options;
    socket.setNoDelay?.();
    socket.disableRenegotiation?.();

    if (socket.connecting || socket.secureConnecting) {
      socket.once(socket.encrypted ? 'secureConnect' : 'connect', () => {
        try {
          start(this, socket, options);
        } catch (error) {
          socket.destroy(error);
        }
      });
    } else start(this, socket, options);

    // The socket may have read something already.
    process.nextTick(() => {
      if (!socket.readableLength) return;
      for (let bytes; (bytes = socket.read()) !== null; ) this[kHandle]?.receive(bytes);
    });
  }

  get encrypted() {
    return this[kEncrypted];
  }

  get alpnProtocol() {
    return this[kAlpnProtocol];
  }

  get originSet() {
    return this.encrypted && !this.destroyed ? [...originsOf(this)] : undefined;
  }

  get connecting() {
    return !this[kState].isReady;
  }

  get closed() {
    return this[kState].isClosed;
  }

  get destroyed() {
    return this[kState].isDestroyed;
  }

  [kUpdateTimer]() {
    if (!this.destroyed) refreshTimer(this);
  }

  setNextStreamID(id) {
    if (this.destroyed) throw invalidSession();
    checkNumber(id, 'id');
    if (id <= 0 || id > UINT32) throw outOfRange('id', `> 0 and <= ${UINT32}`, id);
    this[kHandle].setNextId(id);
  }

  setLocalWindowSize(size) {
    if (this.destroyed) throw invalidSession();
    checkInteger(size, 'windowSize', 0, 2 ** 31 - 1);
    this[kHandle].resizeWindow(size);
  }

  ping(...args) {
    if (this.destroyed) throw invalidSession();
    const [payload, callback] = typeof args[0] === 'function' ? [undefined, args[0]] : args;
    if (payload) {
      checkBytes(payload, 'payload');
      if (payload.byteLength !== 8) throw pingLength();
    }
    checkFunction(callback, 'callback');
    const done = (isAnswered, duration, answer) => {
      if (isAnswered) callback(null, duration, answer);
      else callback(pingCancelled());
    };
    if (this.connecting || this.closed) {
      process.nextTick(done, false);
      return undefined;
    }
    return this[kHandle].ping(payload || undefined, done);
  }

  [Symbol.for('nodejs.util.inspect.custom')](depth) {
    const describe = () => ({
      type: this.type,
      closed: this.closed,
      destroyed: this.destroyed,
      state: this.state,
      localSettings: this.localSettings,
      remoteSettings: this.remoteSettings,
    });
    return shown(depth, 'Http2Session', describe) ?? this;
  }

  /** The socket, without what would disturb the session. */
  get socket() {
    if (this[kProxySocket] === null) this[kProxySocket] = new Proxy(this, socketTraps);
    return this[kProxySocket];
  }

  get type() {
    return this[kIsServer] ? 0 : 1;
  }

  get goawayCode() {
    return this[kState].goawayCode || NO_ERROR;
  }

  get goawayLastStreamID() {
    return this[kState].goawayLastStreamID || 0;
  }

  get pendingSettingsAck() {
    return this[kState].pendingAcks > 0;
  }

  get state() {
    if (this.connecting || this.destroyed) return {};
    const [
      effectiveLocalWindowSize, effectiveRecvDataLength, nextStreamID, localWindowSize, lastProcStreamID,
      remoteWindowSize, outboundQueueSize, deflateDynamicTableSize, inflateDynamicTableSize,
    ] = this[kHandle].state();
    return {
      effectiveLocalWindowSize,
      effectiveRecvDataLength,
      nextStreamID,
      localWindowSize,
      lastProcStreamID,
      remoteWindowSize,
      outboundQueueSize,
      deflateDynamicTableSize,
      inflateDynamicTableSize,
    };
  }

  get localSettings() {
    if (this[kLocalSettings] !== undefined) return this[kLocalSettings];
    if (this.destroyed || this.connecting) return {};
    this[kLocalSettings] = settingsFrom(this[kHandle].settingsOf(true));
    return this[kLocalSettings];
  }

  get remoteSettings() {
    if (this[kRemoteSettings] !== undefined) return this[kRemoteSettings];
    if (this.destroyed || this.connecting) return {};
    const { remoteCustomSettings = [] } = this[kOptions];
    this[kRemoteSettings] = settingsFrom(this[kHandle].settingsOf(false), remoteCustomSettings);
    return this[kRemoteSettings];
  }

  settings(settings, callback) {
    if (this.destroyed) throw invalidSession();
    checkOptionalObject(settings, 'settings');
    checkSettings(settings);
    if (callback) checkFunction(callback, 'callback');
    this[kState].pendingAcks++;
    const own = { ...settings };
    const acknowledged = (_, duration) => {
      this[kState].pendingAcks--;
      this[kLocalSettings] = undefined;
      const { localSettings } = this;
      callback?.(null, localSettings, duration);
      this.emit('localSettings', localSettings);
    };
    const send = () => {
      if (!isAlive(this)) return;
      if (!this[kHandle].settings(pairsOf(own), acknowledged)) this.destroy(tooManySettings());
    };
    if (this.connecting) this.once('connect', send);
    else send();
  }

  goaway(code = NO_ERROR, last = 0, data = undefined) {
    if (this.destroyed) throw invalidSession();
    if (data !== undefined) checkBytes(data, 'opaqueData');
    checkNumber(code, 'code');
    checkNumber(last, 'lastStreamID');
    const send = () => {
      if (isAlive(this)) this[kHandle].goaway(code, last, data);
    };
    if (this.connecting) this.once('connect', send);
    else send();
  }

  destroy(reason = NO_ERROR, code = undefined) {
    if (this.destroyed) return;
    let [error, own] = [reason, code];
    if (typeof reason === 'number') {
      own = reason;
      error = reason === NO_ERROR ? undefined : sessionError(reason);
    }
    if (own === undefined && error != null) own = INTERNAL_ERROR;
    closeSession(this, own, error);
  }

  /** Lets the streams that are there finish. */
  close(callback) {
    if (this.closed || this.destroyed) return;
    this[kState].isClosed = true;
    if (typeof callback === 'function') this.once('close', callback);
    this.goaway();
    if (this[kHandle] !== undefined) this[kHandle].isClosing = true;
    this[kMaybeDestroy]();
  }

  [captureRejectionSymbol](error, event, ...args) {
    if (event === 'stream') args[0].destroy(error);
    else this.destroy(error);
  }

  /** Destroys a session with an error, or one that is closed and has nothing left to do. */
  [kMaybeDestroy](error) {
    if (error == null) {
      const { pendingStreams, streams } = this[kState];
      const isBusy = pendingStreams.size > 0 || streams.size > 0 || this[kHandle]?.hasPending();
      if (!this.closed || isBusy) return;
    }
    this.destroy(error);
  }

  ref() {
    this[kSocket]?.ref?.();
  }

  unref() {
    this[kSocket]?.unref?.();
  }
}

Object.defineProperty(Http2Session.prototype, 'setTimeout', {
  configurable: true,
  enumerable: true,
  writable: true,
  value: setInactivityTimeout,
});

function checkBytes(value, name) {
  if (!ArrayBuffer.isView(value)) {
    throw invalidArgumentType(name, 'an instance of Buffer, TypedArray, or DataView', value);
  }
}
