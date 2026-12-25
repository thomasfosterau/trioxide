// node:dgram, over UDP sockets on Tokio.

import { Buffer } from 'buffer';
import { EventEmitter, addAbortListener } from 'events';
import { lookup as systemLookup } from 'internal/dns/lookup';
import {
  checkFunction,
  checkInteger,
  checkNumber,
  checkString,
  codedError,
  describedError,
  describeSystemError,
  invalidArgumentType,
  received,
  systemError,
} from 'internal/errors';
import { NativeHandle } from 'internal/handles';
import { provide, provided } from 'internal/optional';
import { hold_descriptor } from 'native:held';
import {
  addresses,
  bind,
  bind_held,
  buffer_size,
  close,
  connect,
  hold,
  hold_bound,
  membership,
  queued,
  receive,
  reference,
  send,
  set_option,
} from 'native:udp';

const kState = Symbol('state symbol');
const [UNBOUND, BINDING, BOUND] = [0, 1, 2];
const [DISCONNECTED, CONNECTING, CONNECTED] = [0, 1, 2];
const VIEWS = 'of type string or an instance of Buffer, TypedArray, or DataView';

const notRunning = () => codedError(Error, 'ERR_SOCKET_DGRAM_NOT_RUNNING', 'Not running');
const isConnected = () => codedError(Error, 'ERR_SOCKET_DGRAM_IS_CONNECTED', 'Already connected');
const notConnected = () => codedError(Error, 'ERR_SOCKET_DGRAM_NOT_CONNECTED', 'Not connected');

function checkPort(port) {
  const isNumber = typeof port === 'number' || (typeof port === 'string' && port.trim() !== '');
  if (isNumber && +port === +port >>> 0 && port <= 0xffff && +port !== 0) return port | 0;
  const text = `Port should be > 0 and < 65536.${received(port)}.`;
  throw codedError(RangeError, 'ERR_SOCKET_BAD_PORT', text);
}

/** The error of an operation at an address, which Node names in its message. */
function addressError([code, errno], syscall, address, port) {
  let text = `${syscall} ${code}`;
  if (port && port > 0) text += ` ${address}:${port}`;
  else if (address) text += ` ${address}`;
  const error = Object.assign(new Error(text), { errno, code, syscall, address });
  if (port) error.port = port;
  return error;
}

export function Socket(type, listener) {
  EventEmitter.call(this);
  const options = type !== null && typeof type === 'object' ? type : {};
  if (options === type) type = options.type;
  const { ipv6Only, lookup = systemLookup, recvBufferSize, reuseAddr, reusePort, sendBufferSize, signal } = options;
  if (recvBufferSize) checkInteger(recvBufferSize, 'options.recvBufferSize', 0, 2 ** 32 - 1);
  if (sendBufferSize) checkInteger(sendBufferSize, 'options.sendBufferSize', 0, 2 ** 32 - 1);
  checkFunction(lookup, 'lookup');
  if (type !== 'udp4' && type !== 'udp6') {
    const text = 'Bad socket type specified. Valid types are: udp4, udp6';
    throw codedError(TypeError, 'ERR_SOCKET_BAD_TYPE', text);
  }
  this.type = type;
  if (typeof listener === 'function') this.on('message', listener);
  this[kState] = {
    handle: undefined,
    isOpen: true,
    isReferenced: true,
    bindState: UNBOUND,
    connectState: DISCONNECTED,
    queue: undefined,
    ipv6Only,
    reuseAddr,
    reusePort,
    recvBufferSize,
    sendBufferSize,
    lookup: (address, callback) =>
      type === 'udp4' ? lookup(address || '127.0.0.1', 4, callback) : lookup(address || '::1', 6, callback),
  };
  if (signal === undefined) return;
  if (signal === null || typeof signal !== 'object' || !('aborted' in signal)) {
    throw invalidArgumentType('options.signal', 'an instance of AbortSignal', signal);
  }
  const abort = () => {
    if (this[kState].isOpen) this.close();
  };
  if (signal.aborted) abort();
  else {
    const listening = addAbortListener(signal, abort);
    this.once('close', () => listening[Symbol.dispose]());
  }
}
Object.setPrototypeOf(Socket.prototype, EventEmitter.prototype);
Object.setPrototypeOf(Socket, EventEmitter);

export function createSocket(type, listener) {
  return new Socket(type, listener);
}

function check(socket) {
  if (!socket[kState].isOpen) throw notRunning();
}

/** Makes the system's socket. */
function open(socket, ip, port) {
  const state = socket[kState];
  const handle = bind(ip, port, Boolean(state.reuseAddr), Boolean(state.reusePort), Boolean(state.ipv6Only));
  if (typeof handle !== 'number') return handle;
  use(state, handle);
  return undefined;
}

function use(state, handle) {
  state.handle = handle;
  if (!state.isReferenced) reference(handle, false);
}

/** Uses a socket that has an address. */
function startWith(socket, own, onClose) {
  const state = socket[kState];
  const handle = bind_held(own.id);
  if (typeof handle !== 'number') {
    state.bindState = UNBOUND;
    socket.emit('error', systemError(handle, 'open'));
    return;
  }
  if (state.handle !== undefined) close(state.handle);
  state.onClose = onClose;
  use(state, handle);
  start(socket);
}

/** Has the process that started this one bind a socket, if they are of a `node:cluster`. */
function bindElsewhere(socket, query, isExclusive) {
  const cluster = provided('cluster');
  if (cluster?.isWorker !== true || isExclusive) return false;
  const state = socket[kState];
  const flags = (state.ipv6Only ? 1 : 0) | (state.reuseAddr ? 4 : 0);
  cluster._getServer(socket, { ...query, addressType: socket.type, flags }, (error, own, onClose) => {
    if (error) {
      state.bindState = UNBOUND;
      socket.emit('error', error);
    } else if (state.isOpen) startWith(socket, own, onClose);
    else own.close();
  });
  return true;
}

function start(socket) {
  const state = socket[kState];
  state.bindState = BOUND;
  receive(state.handle, (data, address, family, port) => {
    if (data === undefined) socket.emit('error', systemError(address, 'recvmsg'));
    else socket.emit('message', data, { address, family, port, size: data.length });
  });
  if (state.recvBufferSize) bufferSize(socket, state.recvBufferSize, true);
  if (state.sendBufferSize) bufferSize(socket, state.sendBufferSize, false);
  socket.emit('listening');
}

function bufferSize(socket, size, isReceiving) {
  if (size >>> 0 !== size) {
    throw codedError(TypeError, 'ERR_SOCKET_BAD_BUFFER_SIZE', 'Buffer size must be a positive integer');
  }
  const { handle } = socket[kState];
  const result = handle === undefined ? ['EBADF', -9] : buffer_size(handle, size, isReceiving);
  if (typeof result === 'number') return result;
  const [code, errno] = result;
  const syscall = `uv_${isReceiving ? 'recv' : 'send'}_buffer_size`;
  const info = { errno, code, message: describeSystemError(code), syscall };
  throw describedError('ERR_SOCKET_BUFFER_SIZE', 'Could not get or set buffer size', info);
}

function enqueue(socket, action) {
  const state = socket[kState];
  if (state.queue === undefined) {
    state.queue = [];
    const failed = () => {
      socket.removeListener('listening', run);
      state.queue = undefined;
    };
    const run = () => {
      socket.removeListener(EventEmitter.errorMonitor, failed);
      const { queue } = state;
      state.queue = undefined;
      for (const own of queue) own();
    };
    socket.once(EventEmitter.errorMonitor, failed);
    socket.once('listening', run);
  }
  state.queue.push(action);
}

function slice(data, offset, length) {
  if (typeof data === 'string') data = Buffer.from(data);
  else if (!ArrayBuffer.isView(data)) throw invalidArgumentType('buffer', VIEWS, data);
  offset >>>= 0;
  length >>>= 0;
  const isOutside = offset > data.byteLength ? 'offset' : offset + length > data.byteLength && 'length';
  if (isOutside) {
    throw codedError(RangeError, 'ERR_BUFFER_OUT_OF_BOUNDS', `"${isOutside}" is outside of buffer bounds`);
  }
  return Buffer.from(data.buffer, data.byteOffset + offset, length);
}

/** Sets an option. As in Node, one can only once there's a socket of the system's. */
function setOption(socket, name, value, syscall) {
  const { handle, isOpen } = socket[kState];
  if (!isOpen) throw notRunning();
  const failure = handle === undefined ? ['EBADF', -9] : set_option(handle, name, value);
  if (failure !== 0) throw systemError(failure, syscall);
}

function changeMembership(socket, syscall, isJoining, group, through, source) {
  const state = socket[kState];
  // Joining a group binds the socket.
  if (state.handle === undefined) open(socket, socket.type === 'udp4' ? '0.0.0.0' : '::', 0);
  const own = [state.handle, isJoining, group, through ?? undefined, source];
  const failure = state.handle === undefined ? ['EBADF', -9] : membership(...own);
  if (failure !== 0) throw systemError(failure, syscall);
}

function checkGroup(socket, group) {
  check(socket);
  if (!group) {
    throw codedError(TypeError, 'ERR_MISSING_ARGS', 'The "multicastAddress" argument must be specified');
  }
}

function addressOf([address, family, port]) {
  return { address, family, port };
}

Object.assign(Socket.prototype, {
  bind(...args) {
    check(this);
    const state = this[kState];
    if (state.bindState !== UNBOUND) {
      throw codedError(Error, 'ERR_SOCKET_ALREADY_BOUND', 'Socket is already bound');
    }
    state.bindState = BINDING;
    const callback = args.at(-1);
    if (typeof callback === 'function') {
      const remove = () => {
        this.removeListener('error', remove);
        this.removeListener('listening', listening);
      };
      const listening = () => {
        remove();
        callback.call(this);
      };
      this.on('error', remove);
      this.on('listening', listening);
    }
    let isExclusive = Boolean(state.reusePort);
    let [port, address] = args;
    if (port !== null && typeof port === 'object') {
      if (port instanceof NativeHandle) {
        startWith(this, port);
        return this;
      }
      const { exclusive, fd } = port;
      if (Number.isInteger(fd) && fd > 0) {
        if (bindElsewhere(this, { address: null, port: null, fd }, exclusive)) return this;
        const own = hold_descriptor(fd);
        if (own === undefined) throw systemError(['EINVAL', -22], 'open');
        startWith(this, new NativeHandle(own));
        return this;
      }
      isExclusive = Boolean(exclusive || state.reusePort);
      ({ address, port } = port);
    } else if (typeof address === 'function') address = '';
    if (typeof port === 'function') port = 0;
    address ||= this.type === 'udp4' ? '0.0.0.0' : '::';
    state.lookup(address, (error, ip) => {
      if (!state.isOpen) return;
      if (error) {
        state.bindState = UNBOUND;
        this.emit('error', error);
        return;
      }
      if (bindElsewhere(this, { address: ip, port: port || 0, fd: -1 }, isExclusive)) return;
      const failure = state.handle === undefined ? open(this, ip, port || 0) : undefined;
      if (failure !== undefined) {
        state.bindState = UNBOUND;
        this.emit('error', addressError(failure, 'bind', ip, port));
      } else start(this);
    });
    return this;
  },

  connect(port, address, callback) {
    port = checkPort(port);
    if (typeof address === 'function') {
      callback = address;
      address = '';
    } else address ??= '';
    checkString(address, 'address');
    const state = this[kState];
    if (state.connectState !== DISCONNECTED) throw isConnected();
    state.connectState = CONNECTING;
    if (state.bindState === UNBOUND) this.bind({ port: 0, exclusive: true }, null);
    const run = () => {
      if (callback) this.once('connect', callback);
      state.lookup(address, (error, ip) => {
        if (!state.isOpen) return;
        if (!error) {
          const failure = connect(state.handle, ip, port);
          if (failure !== 0) error = addressError(failure, 'connect', address, port);
        }
        state.connectState = error ? DISCONNECTED : CONNECTED;
        process.nextTick(() => {
          if (!error) this.emit('connect');
          else if (callback) {
            this.removeListener('connect', callback);
            callback(error);
          } else this.emit('error', error);
        });
      });
    };
    if (state.bindState === BOUND) run();
    else enqueue(this, run);
  },
  disconnect() {
    const state = this[kState];
    if (state.connectState !== CONNECTED) throw notConnected();
    const failure = connect(state.handle);
    if (failure !== 0) throw systemError(failure, 'connect');
    state.connectState = DISCONNECTED;
  },

  sendto(buffer, offset, length, port, address, callback) {
    checkNumber(offset, 'offset');
    checkNumber(length, 'length');
    checkNumber(port, 'port');
    checkString(address, 'address');
    this.send(buffer, offset, length, port, address, callback);
  },
  send(buffer, offset, length, port, address, callback) {
    const state = this[kState];
    const isDirect = state.connectState === CONNECTED;
    if (!isDirect) {
      if (address || (port && typeof port !== 'function')) buffer = slice(buffer, offset, length);
      else {
        callback = port;
        port = offset;
        address = length;
      }
    } else {
      if (typeof length === 'number') {
        buffer = slice(buffer, offset, length);
        if (typeof port === 'function') {
          callback = port;
          port = null;
        }
      } else callback = offset;
      if (port || address) throw isConnected();
    }
    let list;
    if (Array.isArray(buffer)) {
      list = buffer.map((own) => (typeof own === 'string' ? Buffer.from(own) : own));
      if (!list.every((own) => ArrayBuffer.isView(own))) {
        throw invalidArgumentType('buffer list arguments', VIEWS, buffer);
      }
    } else if (typeof buffer === 'string') list = [Buffer.from(buffer)];
    else if (ArrayBuffer.isView(buffer)) list = [buffer];
    else throw invalidArgumentType('buffer', VIEWS, buffer);
    if (!isDirect) port = checkPort(port);
    if (typeof callback !== 'function') callback = undefined;
    if (typeof address === 'function') {
      callback = address;
      address = undefined;
    } else if (address != null) checkString(address, 'address');
    check(this);
    if (state.bindState === UNBOUND) this.bind({ port: 0, exclusive: true }, null);
    if (state.bindState !== BOUND) {
      enqueue(this, () => this.send(list, port, address, callback));
      return;
    }

    const size = list.reduce((sum, own) => sum + own.byteLength, 0);
    const transmit = (error, ip) => {
      if (error) {
        process.nextTick(() => (callback ? callback(error) : this.emit('error', error)));
        return;
      }
      if (!state.isOpen) return;
      const finish = (failure) => {
        if (failure === undefined) callback?.(null, size);
        else callback?.(addressError(failure, 'send', address, port));
      };
      const result = send(state.handle, list, ip, ip === undefined ? undefined : port, finish);
      if (result !== undefined) process.nextTick(finish, result === 0 ? undefined : result);
    };
    if (isDirect) transmit(null, undefined);
    else state.lookup(address, transmit);
  },

  close(callback) {
    const state = this[kState];
    if (typeof callback === 'function') this.on('close', callback);
    if (state.queue !== undefined) {
      state.queue.push(() => this.close());
      return this;
    }
    check(this);
    state.isOpen = false;
    if (state.handle !== undefined) close(state.handle);
    state.onClose?.();
    process.nextTick(() => this.emit('close'));
    return this;
  },
  async [Symbol.asyncDispose]() {
    if (!this[kState].isOpen) return;
    await new Promise((resolve) => this.close(resolve));
  },

  address() {
    check(this);
    const { handle } = this[kState];
    if (handle === undefined) throw systemError(['EBADF', -9], 'getsockname');
    return addressOf(addresses(handle));
  },
  remoteAddress() {
    check(this);
    const { connectState, handle } = this[kState];
    if (connectState !== CONNECTED) throw notConnected();
    return addressOf(addresses(handle).slice(3));
  },

  setBroadcast(isOn) {
    setOption(this, 'broadcast', Boolean(isOn), 'setBroadcast');
  },
  setTTL(ttl) {
    checkNumber(ttl, 'ttl');
    setOption(this, 'ttl', ttl, 'setTTL');
    return ttl;
  },
  setMulticastTTL(ttl) {
    checkNumber(ttl, 'ttl');
    setOption(this, 'multicastTTL', ttl, 'setMulticastTTL');
    return ttl;
  },
  setMulticastLoopback(isOn) {
    setOption(this, 'loopback', Boolean(isOn), 'setMulticastLoopback');
    return isOn;
  },
  setMulticastInterface(address) {
    check(this);
    checkString(address, 'interfaceAddress');
    setOption(this, 'interface', address, 'setMulticastInterface');
  },
  addMembership(group, through) {
    checkGroup(this, group);
    changeMembership(this, 'addMembership', true, group, through);
  },
  dropMembership(group, through) {
    checkGroup(this, group);
    changeMembership(this, 'dropMembership', false, group, through);
  },
  addSourceSpecificMembership(source, group, through) {
    check(this);
    checkString(source, 'sourceAddress');
    checkString(group, 'groupAddress');
    changeMembership(this, 'addSourceSpecificMembership', true, group, through, source);
  },
  dropSourceSpecificMembership(source, group, through) {
    check(this);
    checkString(source, 'sourceAddress');
    checkString(group, 'groupAddress');
    changeMembership(this, 'dropSourceSpecificMembership', false, group, through, source);
  },

  ref() {
    const state = this[kState];
    state.isReferenced = true;
    if (state.isOpen && state.handle !== undefined) reference(state.handle, true);
    return this;
  },
  unref() {
    const state = this[kState];
    state.isReferenced = false;
    if (state.isOpen && state.handle !== undefined) reference(state.handle, false);
    return this;
  },
  setRecvBufferSize(size) {
    bufferSize(this, size, true);
  },
  setSendBufferSize(size) {
    bufferSize(this, size, false);
  },
  getRecvBufferSize() {
    return bufferSize(this, 0, true);
  },
  getSendBufferSize() {
    return bufferSize(this, 0, false);
  },
  getSendQueueSize() {
    const { handle } = this[kState];
    return handle === undefined ? 0 : queued(handle)[0];
  },
  getSendQueueCount() {
    const { handle } = this[kState];
    return handle === undefined ? 0 : queued(handle)[1];
  },
});

function holdSocket({ [kState]: { handle, isOpen } }) {
  const own = isOpen && handle !== undefined ? hold(handle) : undefined;
  return typeof own === 'number' ? new NativeHandle(own, true) : undefined;
}

/** A socket with an address that other processes use, or an error. */
function bindForOthers(address, port, flags) {
  const own = hold_bound(address, port, (flags & 4) !== 0, (flags & 1) !== 0);
  return typeof own === 'number' ? new NativeHandle(own, true) : own;
}

provide('dgram', { bind: bindForOthers, createSocket, hold: holdSocket, isSocket: (it) => it instanceof Socket });

export default { createSocket, Socket };
