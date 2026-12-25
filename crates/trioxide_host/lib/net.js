// node:net, over TCP and Unix sockets on Tokio.

import { EventEmitter } from 'events';
import { Duplex } from 'stream';
import {
  checkBoolean,
  checkFunction,
  checkInteger,
  checkString,
  codedError,
  invalidArgumentType,
  invalidArgumentValue,
  received,
  systemError,
} from 'internal/errors';
import { NativeHandle } from 'internal/handles';
import {
  checkAttemptTimeout, connectTo, connectToPath, defaults, observe, stopConnecting,
} from 'internal/net/connect';
import { provided } from 'internal/optional';
import { hold_descriptor } from 'native:held';
import {
  close,
  descriptor,
  has_pending,
  hold,
  hold_bound,
  hold_path,
  ip_version,
  keep_alive,
  listen,
  listen_at,
  listen_held,
  local_address,
  no_delay,
  open_held,
  peer_address,
  read_start,
  read_stop,
  reference,
  reset,
  shutdown,
  write,
} from 'native:tcp';

// How `node:http` takes the data of a socket without a stream in between.
export const kConsume = Symbol('kConsume');
const kHandle = Symbol('kHandle');
const kServer = Symbol('kServer');
/** What a server does with its connections, if they aren't for this process. */
export const kAccept = Symbol('kAccept');
/** What to call when a server closes that other processes share. */
const kShared = Symbol('kShared');
const kTimer = Symbol('kTimer');
const kIsExclusive = Symbol('kIsExclusive');
const kIsOnlyV6 = Symbol('kIsOnlyV6');
const kReusesPort = Symbol('kReusesPort');
const kReading = Symbol('kReading');

const { clearTimeout, setTimeout } = globalThis;

/** `BlockList` and `SocketAddress` are only there if the program names them. */
export const { BlockList, SocketAddress } = provided('blocklist') ?? {};

export const getDefaultAutoSelectFamily = () => defaults.selectsFamily;
export const getDefaultAutoSelectFamilyAttemptTimeout = () => defaults.attemptTimeout;

export function setDefaultAutoSelectFamily(value) {
  checkBoolean(value, 'value');
  defaults.selectsFamily = value;
}

export function setDefaultAutoSelectFamilyAttemptTimeout(value) {
  defaults.attemptTimeout = checkAttemptTimeout(value, 'value');
}

/** The addresses that a socket or a server has nothing to do with. */
function checkBlockList({ blockList }) {
  if (blockList && !BlockList?.isBlockList(blockList)) {
    throw invalidArgumentType('options.blockList', 'an net.BlockList', blockList);
  }
  return blockList || undefined;
}

export const isIP = (text) => ip_version(`${text}`);
export const isIPv4 = (text) => isIP(text) === 4;
export const isIPv6 = (text) => isIP(text) === 6;

function checkPort(port, name) {
  const isValid =
    (typeof port === 'number' || (typeof port === 'string' && port.trim() !== '')) &&
    +port === +port >>> 0 &&
    port <= 0xffff;
  if (isValid) return port | 0;
  throw codedError(
    RangeError,
    'ERR_SOCKET_BAD_PORT',
    `${name} should be >= 0 and < 65536.${received(port)}.`,
  );
}

/** Sorts out the arguments of `listen` and `connect`: options and a callback. */
function normalize(args) {
  let list = args;
  if (list.length === 1 && Array.isArray(list[0])) [list] = list;
  const last = list.at(-1);
  const callback = typeof last === 'function' ? last : null;
  const [first, second] = list;
  if (first !== null && typeof first === 'object') return [first, callback];
  if (typeof first === 'string' && Number.isNaN(Number(first))) return [{ path: first }, callback];
  const options = {};
  if (typeof first !== 'function') options.port = first;
  if (list.length > 1 && typeof second === 'string') options.host = second;
  return [options, callback];
}

export function Socket(options) {
  if (!(this instanceof Socket)) return new Socket(options);
  const own = typeof options === 'number' ? {} : { ...options };
  this.connecting = false;
  this._hadError = false;
  this[kHandle] = own.handle ?? null;
  if (this[kHandle] === null && own.fd !== undefined) {
    checkInteger(own.fd, 'fd', 0, 0x7fff_ffff);
    this[kHandle] = opened(_holdDescriptor(own.fd));
  }
  if (own.blockList) this.blockList = checkBlockList(own);
  this[kServer] = null;
  this[kTimer] = null;
  this[kReading] = false;
  this[kConsume] = null;
  this._host = null;
  this.timeout = 0;
  this.bytesRead = 0;
  this._bytesDispatched = 0;
  this._pendingWrite = null;
  this._names = null;
  Duplex.call(this, {
    ...own,
    allowHalfOpen: Boolean(own.allowHalfOpen),
    emitClose: false,
    autoDestroy: true,
    decodeStrings: false,
  });
  this.on('end', onEnd);
  if (this[kHandle] !== null && !own.pauseOnCreate) this.read(0);
}
Object.setPrototypeOf(Socket.prototype, Duplex.prototype);
Object.setPrototypeOf(Socket, Duplex);

function onEnd() {
  if (!this.allowHalfOpen) this.write = writeAfterEnd;
}

function writeAfterEnd(chunk, encoding, callback) {
  const done = typeof encoding === 'function' ? encoding : callback;
  const error = codedError(Error, 'EPIPE', 'This socket has been ended by the other party');
  Object.defineProperty(error, 'code', { value: 'EPIPE', enumerable: true });
  if (typeof done === 'function') process.nextTick(done, error);
  this.destroy(error);
  return false;
}

/** What arrived: a buffer, `undefined` at the end, or an error. */
function onRead(socket, data) {
  refresh(socket);
  if (data === undefined) {
    socket.push(null);
    socket.read(0);
  } else if (Array.isArray(data)) socket.destroy(systemError(data, 'read'));
  else {
    socket.bytesRead += data.length;
    if (socket[kConsume] !== null) socket[kConsume](data);
    else if (!socket.push(data)) stopReading(socket);
  }
}

function startReading(socket) {
  if (socket[kReading] || socket[kHandle] === null) return;
  socket[kReading] = true;
  read_start(socket[kHandle], (data) => onRead(socket, data));
}

function stopReading(socket) {
  if (!socket[kReading] || socket[kHandle] === null) return;
  socket[kReading] = false;
  read_stop(socket[kHandle]);
}
export { normalize as _normalize, refresh as _refresh, startReading as _startReading, stopReading as _stopReading };

/** Whether something arrived that the program doesn't know of yet, even if it's the end. */
export const _hasPending = (socket) => socket[kHandle] !== null && has_pending(socket[kHandle]);

/** The descriptor of a socket, for another program, or -1. */
export const _descriptorOf = (socket) => (socket[kHandle] === null ? -1 : descriptor(socket[kHandle]));

/** A descriptor of a socket or a server, for another process, or `undefined`. */
export function _hold(it) {
  const handle = it[kHandle];
  if (handle === null || typeof handle === 'object') return undefined;
  const own = hold(handle);
  return typeof own === 'number' ? new NativeHandle(own) : undefined;
}

/** Leaves the connection of a socket to another process. */
export function _detach(socket) {
  names(socket);
  stopReading(socket);
  close(socket[kHandle]);
  socket[kHandle] = null;
  socket[kConsume] = null;
  socket.setTimeout(0);
  if (socket[kServer] !== null) {
    socket[kServer]._connections--;
    socket[kServer] = null;
  }
}

/** The socket of a connection that another process had. */
export const _socketOf = (native) => new Socket({ handle: opened(native), readable: true, writable: true });

function opened(native) {
  const handle = open_held(native.id);
  if (Array.isArray(handle)) throw systemError(handle, 'open');
  return handle;
}

/** A connection that this process only passes on. */
export function _passOn(handle) {
  const own = new NativeHandle(hold(handle));
  close(handle);
  return own;
}

function refresh(socket) {
  socket[kTimer]?.refresh();
}

function names(socket) {
  if (socket[kHandle] === null) return socket._names ?? { local: [], peer: [] };
  socket._names ??= {
    local: local_address(socket[kHandle]) ?? [],
    peer: peer_address(socket[kHandle]) ?? [],
  };
  return socket._names;
}

function send(socket, chunks, callback) {
  if (socket.connecting) {
    socket._pendingWrite = () => send(socket, chunks, callback);
    socket.once('connect', socket._pendingWrite);
    return;
  }
  if (socket[kHandle] === null) {
    callback(codedError(Error, 'ERR_SOCKET_CLOSED', 'Socket is closed'));
    return;
  }
  refresh(socket);
  const isDone = write(socket[kHandle], chunks, (failure) => {
    if (socket.destroyed) {
      callback(codedError(Error, 'ERR_SOCKET_CLOSED_BEFORE_CONNECTION', 'Socket closed'));
      return;
    }
    refresh(socket);
    if (failure === undefined) callback();
    else callback(systemError(failure, 'write'));
  });
  if (isDone) callback();
}

function onConnect(socket, handle) {
  socket[kHandle] = handle;
  socket.connecting = false;
  if (socket._noDelay) socket.setNoDelay(true);
  if (socket._keepAlive !== undefined) socket.setKeepAlive(true, socket._keepAlive);
  if (socket._isUnreferenced) reference(handle, false);
  refresh(socket);
  socket.emit('connect');
  socket.emit('ready');
  if (!socket.isPaused()) socket.read(0);
}

const socketMembers = {
  _read() {
    if (this.connecting || this[kHandle] === null) {
      if (this.connecting) this.once('connect', () => this._read());
    } else startReading(this);
  },
  _write(chunk, encoding, callback) {
    this._bytesDispatched += typeof chunk === 'string' ? Buffer.byteLength(chunk, encoding) : chunk.length;
    send(this, [chunk, encoding], callback);
  },
  _writev(chunks, callback) {
    const list = [];
    for (const { chunk, encoding } of chunks) {
      this._bytesDispatched += typeof chunk === 'string' ? Buffer.byteLength(chunk, encoding) : chunk.length;
      list.push(chunk, encoding);
    }
    send(this, list, callback);
  },
  _final(callback) {
    if (this.connecting) {
      this.once('connect', () => this._final(callback));
      return;
    }
    if (this[kHandle] === null) {
      callback();
      return;
    }
    const done = (failure) => {
      // The other side may have closed the connection already.
      if (failure === undefined || this.destroyed || failure[0] === 'ENOTCONN') callback();
      else callback(systemError(failure, 'shutdown'));
    };
    if (shutdown(this[kHandle], done)) callback();
  },
  _destroy(error, callback) {
    const wasConnecting = this.connecting;
    this.connecting = false;
    stopConnecting(this);
    clearTimeout(this[kTimer]);
    this[kTimer] = null;
    const handle = this[kHandle];
    const emit = () => this.emit('close', Boolean(error));
    if (handle !== null) {
      names(this);
      this[kHandle] = null;
      close(handle, emit);
      callback(error);
    } else {
      callback(error);
      // Node has a handle from the start of a connection, which takes until later to close.
      if (wasConnecting) setImmediate(emit);
      else process.nextTick(emit);
    }
    const server = this[kServer];
    if (server !== null) {
      this[kServer] = null;
      server._connections--;
      emitCloseIfDone(server);
    }
  },
  destroySoon() {
    if (this.writable) this.end();
    if (this.writableFinished) this.destroy();
    else this.once('finish', this.destroy);
  },
  resetAndDestroy() {
    if (this[kHandle] !== null) reset(this[kHandle]);
    return this.destroy(
      this[kHandle] === null ? codedError(Error, 'ERR_SOCKET_CLOSED', 'Socket is closed') : undefined,
    );
  },
  connect(...args) {
    const [options, callback] = normalize(args);
    const { path } = options;
    if (path) checkString(path, 'options.path');
    else if (options.port === undefined) {
      throw codedError(
        TypeError,
        'ERR_MISSING_ARGS',
        'The "options" or "port" or "path" argument must be specified',
      );
    }
    const port = path ? undefined : checkPort(options.port, 'Port');
    const host = options.host || 'localhost';
    if (!path) checkString(host, 'options.host');
    if (this.destroyed) {
      this._readableState.destroyed = false;
      this._writableState.destroyed = false;
    }
    if (callback !== null) this.once('connect', callback);
    this.connecting = true;
    if (options.noDelay) this._noDelay = true;
    if (options.keepAlive) this._keepAlive = options.keepAliveInitialDelay ?? 0;
    const established = (handle, address, startTime) => {
      onConnect(this, handle);
      observe(startTime, address, port);
    };
    if (path) connectToPath(this, path, established);
    else connectTo(this, host, { ...options, port }, established);
    return this;
  },
  setTimeout(delay, callback) {
    if (this.destroyed) return this;
    if (typeof delay !== 'number') throw invalidArgumentType('msecs', 'of type number', delay);
    this.timeout = delay;
    clearTimeout(this[kTimer]);
    this[kTimer] = null;
    if (callback !== undefined) checkFunction(callback, 'callback');
    if (delay === 0) {
      if (callback) this.removeListener('timeout', callback);
    } else {
      this[kTimer] = setTimeout(() => this.emit('timeout'), delay).unref();
      if (callback) this.once('timeout', callback);
    }
    return this;
  },
  setNoDelay(isOn = true) {
    if (this[kHandle] === null) this._noDelay = isOn;
    else no_delay(this[kHandle], isOn);
    return this;
  },
  setKeepAlive(isOn = false, delay = 0) {
    if (this[kHandle] === null) this._keepAlive = isOn ? delay : undefined;
    else keep_alive(this[kHandle], isOn, Math.floor(delay / 1000));
    return this;
  },
  address() {
    const [address, port, family] = names(this).local;
    return address === undefined ? {} : { address, family, port };
  },
  ref() {
    this._isUnreferenced = false;
    if (this[kHandle] !== null) reference(this[kHandle], true);
    return this;
  },
  unref() {
    this._isUnreferenced = true;
    if (this[kHandle] !== null) reference(this[kHandle], false);
    return this;
  },
  pause() {
    if (this[kConsume] === null && !this.destroyed && !this.connecting) stopReading(this);
    return Duplex.prototype.pause.call(this);
  },
  resume() {
    if (this[kConsume] === null && !this.connecting) startReading(this);
    return Duplex.prototype.resume.call(this);
  },
  get bytesWritten() {
    return this._bytesDispatched + (this.writableLength ?? 0);
  },
  get pending() {
    return this[kHandle] === null || this.connecting;
  },
  get readyState() {
    if (this.connecting) return 'opening';
    if (this.readable && this.writable) return 'open';
    if (this.readable) return 'readOnly';
    return this.writable ? 'writeOnly' : 'closed';
  },
  get remoteAddress() {
    return names(this).peer[0];
  },
  get remotePort() {
    return names(this).peer[1];
  },
  get remoteFamily() {
    return names(this).peer[2];
  },
  get localAddress() {
    return names(this).local[0];
  },
  get localPort() {
    return names(this).local[1];
  },
  get localFamily() {
    return names(this).local[2];
  },
};
Object.defineProperties(Socket.prototype, Object.getOwnPropertyDescriptors(socketMembers));

export function connect(...args) {
  const [options, callback] = normalize(args);
  const socket = new Socket(options);
  if (options.timeout) socket.setTimeout(options.timeout);
  if (options.timeout) socket.setTimeout(options.timeout);
  return socket.connect(...(callback === null ? [options] : [options, callback]));
}
export { connect as createConnection };

// Servers

export function Server(options, listener) {
  if (!(this instanceof Server)) return new Server(options, listener);
  EventEmitter.call(this);
  let own = options;
  if (typeof options === 'function') {
    own = {};
    this.on('connection', options);
  } else if (options == null || typeof options === 'object') {
    own = { ...options };
    if (typeof listener === 'function') this.on('connection', listener);
  } else throw invalidArgumentType('options', 'of type object', options);
  this._connections = 0;
  this[kHandle] = null;
  this._isUnreferenced = false;
  if (own.blockList) this.blockList = checkBlockList(own);
  this.allowHalfOpen = own.allowHalfOpen || false;
  this.pauseOnConnect = Boolean(own.pauseOnConnect);
  this.noDelay = Boolean(own.noDelay);
  this.keepAlive = Boolean(own.keepAlive);
  this.keepAliveInitialDelay = own.keepAliveInitialDelay ?? 0;
  this.highWaterMark = own.highWaterMark;
  this._usingWorkers = false;
  this._workers = [];
}
Object.setPrototypeOf(Server.prototype, EventEmitter.prototype);
Object.setPrototypeOf(Server, EventEmitter);

function onConnection(server, handle) {
  if (server[kAccept] !== undefined) {
    server[kAccept](handle);
    return;
  }
  if (server.blockList) {
    const [address] = peer_address(handle) ?? [];
    if (isIP(address) && server.blockList.check(address, `ipv${isIP(address)}`)) {
      close(handle);
      return;
    }
  }
  const socket = server._createSocket({
    handle,
    allowHalfOpen: server.allowHalfOpen,
    pauseOnCreate: server.pauseOnConnect,
    highWaterMark: server.highWaterMark,
  });
  if (server.maxConnections != null && server._connections >= server.maxConnections) {
    const [remoteAddress, remotePort, remoteFamily] = names(socket).peer;
    const [localAddress, localPort, localFamily] = names(socket).local;
    socket.destroy();
    server.emit('drop', {
      localAddress,
      localPort,
      localFamily,
      remoteAddress,
      remotePort,
      remoteFamily,
    });
    return;
  }
  if (server.noDelay) no_delay(handle, true);
  if (server.keepAlive) socket.setKeepAlive(true, server.keepAliveInitialDelay);
  server._connections++;
  socket.server = server;
  socket[kServer] = server;
  server.emit('connection', socket);
}

function emitCloseIfDone(server) {
  if (server[kHandle] !== null || server._connections > 0) return;
  process.nextTick(() => server.emit('close'));
}

const isFake = (handle) => typeof handle === 'object';

function referTo(handle, isReferenced) {
  if (!isFake(handle)) reference(handle, isReferenced);
  else if (isReferenced) handle.ref();
  else handle.unref();
}

/** Has the process that started this one listen, if they are of a `node:cluster`. */
function listenElsewhere(server, options, backlog) {
  const cluster = provided('cluster');
  if (cluster?.isWorker !== true || server[kIsExclusive]) return false;
  const { address, port } = options;
  cluster._getServer(server, { ...options, backlog }, (error, handle, onClose) => {
    if (error) {
      server._isListening = false;
      server.emit('error', error);
    } else if (handle instanceof NativeHandle) {
      server[kShared] = onClose;
      serve(server, listenHeld(server, handle, backlog), address, port);
    } else {
      handle.owner = server;
      handle.accept = (own) => onConnection(server, opened(own));
      serve(server, handle, address, port);
    }
  });
  return true;
}

const listenHeld = (server, own, backlog) =>
  listen_held(own.id, backlog, (handle) => onConnection(server, handle));

/** A socket with an address that another process is to listen on, or an error. */
export function _bind(address, port, isOnlyV6, { readableAll, writableAll } = {}) {
  let own;
  if (port < 0) own = hold_path(address, modeOf(readableAll, writableAll));
  else {
    own = hold_bound(address ?? '::', port, isOnlyV6);
    if (address === null && Array.isArray(own)) own = hold_bound('0.0.0.0', port, false);
  }
  return Array.isArray(own) ? own : new NativeHandle(own);
}

function listenOn(server, address, port, backlog) {
  const { [kIsOnlyV6]: isOnlyV6, [kReusesPort]: reusesPort } = server;
  const query = { address: address ?? null, port, addressType: address && isIP(address) === 6 ? 6 : 4 };
  if (listenElsewhere(server, { ...query, fd: undefined, flags: isOnlyV6 ? 1 : 0 }, backlog)) return;
  const onOpen = (handle) => onConnection(server, handle);
  const open = (at) => listen(at, port, backlog, onOpen, isOnlyV6, reusesPort);
  let own = address ?? '::';
  let handle = open(own);
  // A system without IPv6.
  if (address === undefined && Array.isArray(handle) && handle[0] !== 'EADDRINUSE') {
    own = '0.0.0.0';
    handle = open(own);
  }
  serve(server, handle, own, port);
}

const modeOf = (readableAll, writableAll) => (readableAll === true ? 0o444 : 0) | (writableAll === true ? 0o222 : 0);

function listenAt(server, { path, readableAll, writableAll }, backlog) {
  const mode = modeOf(readableAll, writableAll);
  server._pipeName = path;
  const query = { address: path, port: -1, addressType: -1, fd: undefined, flags: undefined, readableAll, writableAll };
  if (listenElsewhere(server, query, backlog)) return;
  serve(server, listen_at(path, backlog, mode, (handle) => onConnection(server, handle)), path, -1);
}

/** Listens to what something else made a socket of. Returns whether `options` says to. */
function listenToOwn(server, options) {
  const { backlog = 511, fd } = options;
  let own;
  if (options instanceof NativeHandle) own = options;
  else if (options instanceof Server) own = _hold(options);
  else if (typeof fd !== 'number' || fd < 0) return false;
  server._isListening = true;
  if (own === undefined) {
    const query = { address: null, port: null, addressType: null, fd, flags: undefined };
    if (fd !== undefined && listenElsewhere(server, query, backlog)) return true;
    own = _holdDescriptor(fd);
  }
  server._pipeName = options._pipeName;
  serve(server, Array.isArray(own) ? own : listenHeld(server, own, backlog), undefined, undefined);
  return true;
}

/** Takes a descriptor of the program's. Returns an error if there's none. */
export function _holdDescriptor(fd, isPacket) {
  const own = fd === undefined ? undefined : hold_descriptor(fd);
  return own === undefined ? ['EINVAL', -22] : new NativeHandle(own, isPacket);
}

function serve(server, handle, address, port) {
  if (Array.isArray(handle)) {
    server._isListening = false;
    const error = systemError(handle, 'listen', address, port);
    process.nextTick(() => server.emit('error', error));
    return;
  }
  server[kHandle] = handle;
  server._connectionKey = `${isIP(address ?? '::')}:${address}:${port}`;
  if (server._isUnreferenced) referTo(handle, false);
  process.nextTick(() => {
    if (server[kHandle] !== null) server.emit('listening');
  });
}

const serverMembers = {
  _createSocket(options) {
    return new Socket(options);
  },
  listen(...args) {
    const [options, callback] = normalize(args);
    if (this._isListening) {
      throw codedError(
        Error,
        'ERR_SERVER_ALREADY_LISTEN',
        'Listen method has been called more than once without closing.',
      );
    }
    if (callback !== null) this.once('listening', callback);
    const { exclusive, host, ipv6Only, reusePort, signal } = options;
    this[kIsExclusive] = Boolean(exclusive || reusePort);
    this[kIsOnlyV6] = Boolean(ipv6Only);
    this[kReusesPort] = Boolean(reusePort);
    if (listenToOwn(this, options)) return this;
    const [first] = args;
    const isPortLeftOut =
      args.length === 0 ||
      typeof first === 'function' ||
      (first == null && args.length > 0) ||
      ('port' in options && options.port == null);
    const usesPath = !isPortLeftOut && options.port === undefined && Boolean(options.path);
    if (usesPath && typeof options.path !== 'string') throw invalidArgumentValue('options', options);
    if (usesPath && options.path.startsWith('\0') && (options.readableAll || options.writableAll)) {
      const reason = 'can not set readableAll or writableAllt to true when path is abstract unix socket';
      throw invalidArgumentValue('options', options, reason);
    }
    if (!isPortLeftOut && !('port' in options) && !usesPath) {
      if ('path' in options) throw invalidArgumentValue('options', options);
      throw invalidArgumentValue('options', options, 'must have the property "port" or "path"');
    }
    const port = isPortLeftOut || usesPath ? 0 : checkPort(options.port, 'options.port');
    const backlog = options.backlog || args.slice(1, 3).find((it) => typeof it === 'number') || 511;
    this._isListening = true;
    if (signal) {
      if (signal.aborted) process.nextTick(() => this.close());
      else signal.addEventListener('abort', () => this.close(), { once: true });
    }
    if (usesPath) listenAt(this, options, backlog);
    else if (!host) listenOn(this, undefined, port, backlog);
    else if (isIP(host)) listenOn(this, host, port, backlog);
    else {
      lookup(host, (addresses) => {
        if (!this._isListening) return;
        if (addresses === undefined) {
          const error = systemError(['ENOTFOUND', -3008], 'getaddrinfo');
          error.message += ` ${host}`;
          error.hostname = host;
          this._isListening = false;
          this.emit('error', error);
        } else listenOn(this, addresses[0], port, backlog);
      });
    }
    return this;
  },
  close(callback) {
    if (typeof callback === 'function') {
      if (this[kHandle] === null) {
        this.once('close', () => {
          callback(codedError(Error, 'ERR_SERVER_NOT_RUNNING', 'Server is not running.'));
        });
      } else this.once('close', callback);
    }
    this._isListening = false;
    const handle = this[kHandle];
    this[kHandle] = null;
    this[kShared]?.();
    this[kShared] = undefined;
    if (this._usingWorkers) {
      let left = this._workers.length;
      const onClose = () => {
        if (--left !== 0) return;
        this._connections = 0;
        emitCloseIfDone(this);
      };
      // Until all of them have answered.
      this._connections++;
      for (const list of this._workers.slice()) list.close(onClose);
    }
    if (handle === null) emitCloseIfDone(this);
    else if (isFake(handle)) {
      handle.close();
      emitCloseIfDone(this);
    } else close(handle, () => emitCloseIfDone(this));
    return this;
  },
  address() {
    // A closed server still has its path.
    if (this[kHandle] === null) return this._pipeName ?? null;
    const handle = this[kHandle];
    if (isFake(handle)) return handle.address === undefined ? this._pipeName : { ...handle.address };
    const address = local_address(handle);
    if (address === undefined) return this._pipeName;
    const [ip, port, family] = address;
    return { address: ip, family, port };
  },
  getConnections(callback) {
    if (!this._usingWorkers) {
      process.nextTick(callback, null, this._connections);
      return this;
    }
    // The others know of the connections that they were given.
    let left = this._workers.length;
    let total = this._connections;
    const onCount = (error, count) => {
      if (error) {
        left = -1;
        process.nextTick(callback, error);
        return;
      }
      total += count;
      if (--left === 0) process.nextTick(callback, null, total);
    };
    for (const list of this._workers) list.getConnections(onCount);
    if (left === 0) process.nextTick(callback, null, total);
    return this;
  },
  _setupWorker(list) {
    this._usingWorkers = true;
    this._workers.push(list);
    list.once('exit', () => {
      this._workers.splice(this._workers.indexOf(list), 1);
    });
  },
  ref() {
    this._isUnreferenced = false;
    if (this[kHandle] !== null) referTo(this[kHandle], true);
    return this;
  },
  unref() {
    this._isUnreferenced = true;
    if (this[kHandle] !== null) referTo(this[kHandle], false);
    return this;
  },
  get listening() {
    return this[kHandle] !== null;
  },
  async [Symbol.asyncDispose]() {
    if (this[kHandle] === null) return;
    await new Promise((resolve, reject) => {
      this.close((error) => (error ? reject(error) : resolve()));
    });
  },
};
Object.defineProperties(Server.prototype, Object.getOwnPropertyDescriptors(serverMembers));

export function createServer(options, listener) {
  return new Server(options, listener);
}

export { Socket as Stream };
export default {
  BlockList,
  Server,
  Socket,
  SocketAddress,
  Stream: Socket,
  connect,
  createConnection: connect,
  createServer,
  getDefaultAutoSelectFamily,
  getDefaultAutoSelectFamilyAttemptTimeout,
  isIP,
  isIPv4,
  isIPv6,
  setDefaultAutoSelectFamily,
  setDefaultAutoSelectFamilyAttemptTimeout,
};
