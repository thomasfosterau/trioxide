// `tls.TLSSocket`: a socket whose data goes through a filter that encrypts and decrypts it. What it
// encrypts goes to a connection of its own, or to another stream.

import { Socket, _refresh, _stopReading, kConsume } from 'net';
import { checkString, codedError, invalidArgumentType } from 'internal/errors';
import { required } from 'internal/optional';
import { SUITES, checked, unsupported } from 'internal/tls/options';

const kFilter = Symbol('kFilter');
const kAbout = Symbol('kAbout');
const kHello = Symbol('kHello');
const kInner = Symbol('kInner');
const kPlain = Symbol('kPlain');
const kOpen = Symbol('kOpen');

/** What makes the functions of a connection for each side, once its part of the module is there. */
export const factories = { __proto__: null, client: undefined, server: undefined };

const OPENSSL_NAMES = new Map(SUITES.map(([name, standard]) => [standard, name]));
const GROUPS = { __proto__: null, X25519: ['X25519', 253], secp256r1: ['prime256v1', 256], secp384r1: ['secp384r1', 384] };

export class TLSSocket extends Socket {
  /** The library gives `session`, the connection's functions if they exist, or `open`, which makes
   * those of a client. */
  constructor(inner, options = {}) {
    const { allowHalfOpen, highWaterMark, signal, handle, pauseOnCreate, session, isServer = false } = options;
    const open = options.open ?? ((changes) => factories.client({ ...options, ...changes }));
    const own = session ?? (isServer ? factories.server(options) : open({}));
    super({
      allowHalfOpen: inner ? inner.allowHalfOpen : allowHalfOpen,
      highWaterMark,
      signal,
      ...(handle === undefined ? {} : { handle, pauseOnCreate }),
    });
    const isReady = Array.isArray(own);
    this[kFilter] = isReady ? own[0] : null;
    this[kAbout] = isReady ? own[1] : null;
    this[kHello] = isReady ? null : { ...own, chunks: [], isChoosing: false };
    this[kInner] = null;
    this[kPlain] = null;
    // Until the handshake starts
    this[kOpen] = isServer ? null : open;
    this._session = undefined;
    this._tellsSessions = false;
    this.encrypted = true;
    this.authorized = false;
    this.authorizationError = null;
    this.alpnProtocol = null;
    this.servername = null;
    this._sentName = undefined;
    this.secureConnecting = true;
    this._isServer = isServer;
    this._requestCert = !isServer || Boolean(options.requestCert);
    this._authorities = options.ca ?? options.secureContext;
    this._version = null;
    // What is wrong with the other side's certificate, and what decides whether to go on
    this._problem = null;
    this._agrees = undefined;
    if (inner) adopt(this, inner);
    else if (!isServer) this.once('connect', () => decrypt(this, undefined));
  }

  // `net` gives what arrives to this function, and `node:http` sets the one that gets the rest.
  get [kConsume]() {
    return receive;
  }

  set [kConsume](consume) {
    this[kPlain] = consume;
  }

  _read(size) {
    // The constructor of a socket reads before there is anything else.
    if (!this[kInner]) super._read(size);
    else this[kInner].resume();
  }

  resume() {
    // Something may have taken what arrived before, and then no `_read` was answered.
    if (this[kPlain] === null && !this.connecting) this._read();
    return super.resume();
  }

  _write(chunk, encoding, callback) {
    encrypt(this, [chunk, encoding], false, callback);
  }

  _writev(chunks, callback) {
    encrypt(this, chunks.flatMap(({ chunk, encoding }) => [chunk, encoding]), false, callback);
  }

  _final(callback) {
    encrypt(this, [], true, (error) => {
      if (error || this.destroyed) callback(error);
      else if (this[kInner] === null) super._final(callback);
      else {
        this[kInner].end();
        callback();
      }
    });
  }

  _destroy(error, callback) {
    this[kInner]?.destroy();
    super._destroy(error, callback);
  }

  get pending() {
    return this[kInner] === null ? super.pending : this.connecting;
  }

  getProtocol() {
    return this.destroyed ? null : this._version;
  }

  /** Everything the native side can tell: see `about` in `tls.rs`. */
  _about() {
    return this.destroyed || this[kAbout] === null ? undefined : this[kAbout]();
  }

  getCipher() {
    const standardName = this._about()?.[2];
    if (standardName === undefined) return this.destroyed ? null : {};
    const version = standardName.includes('_WITH_') ? 'TLSv1.2' : 'TLSv1.3';
    return { name: OPENSSL_NAMES.get(standardName), standardName, version };
  }

  getEphemeralKeyInfo() {
    if (this.destroyed || this._isServer) return null;
    const group = GROUPS[this._about()?.[3]];
    return group === undefined ? {} : { type: 'ECDH', name: group[0], size: group[1] };
  }

  getPeerCertificate(isDetailed) {
    if (this.destroyed) return null;
    return certificates('getPeerCertificate').describe(this, 0, isDetailed);
  }

  getCertificate() {
    if (this.destroyed) return null;
    return certificates('getCertificate').describe(this, 1, true);
  }

  getPeerX509Certificate() {
    return this.destroyed ? undefined : certificates('getPeerX509Certificate').create(this, 0);
  }

  getX509Certificate() {
    return this.destroyed ? undefined : certificates('getX509Certificate').create(this, 1);
  }

  isSessionReused() {
    return this.destroyed ? null : this._about()?.[4] === true;
  }

  /** The name that `sessions.rs` has for the session, or one that it doesn't know as long as the
   * session can't be resumed. */
  getSession() {
    if (this.destroyed) return null;
    return this.secureConnecting ? undefined : (this._session ?? Buffer.alloc(32));
  }

  getTLSTicket() {
    return this.destroyed ? null : undefined;
  }

  setSession(session) {
    if (this[kOpen] !== null) [this[kFilter], this[kAbout]] = this[kOpen]({ session });
  }

  exportKeyingMaterial(length, label, context) {
    if (typeof length !== 'number') throw invalidArgumentType('length', 'of type number', length);
    checkString(label, 'label');
    if (context !== undefined && !ArrayBuffer.isView(context)) {
      throw invalidArgumentType('context', 'an instance of Buffer, TypedArray, or DataView', context);
    }
    if (this.secureConnecting || this.destroyed) {
      throw codedError(Error, 'ERR_TLS_INVALID_STATE', 'TLS socket connection must be securely established');
    }
    return this[kAbout](length, label, context);
  }

  getFinished() {
    throw unsupported('tlsSocket.getFinished()');
  }

  getPeerFinished() {
    throw unsupported('tlsSocket.getPeerFinished()');
  }

  getSharedSigalgs() {
    throw unsupported('tlsSocket.getSharedSigalgs()');
  }

  setKeyCert() {
    throw unsupported('tlsSocket.setKeyCert()');
  }

  setServername(name) {
    checkString(name, 'name');
    if (this._isServer) {
      throw codedError(Error, 'ERR_TLS_SNI_FROM_SERVER', 'Cannot issue SNI from a TLS server-side socket');
    }
    throw unsupported('tlsSocket.setServername()');
  }

  /** Says whether the size is used, which only matters for how soon data arrives. */
  setMaxSendFragment() {
    return false;
  }

  renegotiate(options, callback) {
    if (callback) process.nextTick(callback, unsupported('Renegotiation'));
    return false;
  }

  // Nobody can renegotiate.
  disableRenegotiation() {}
}

for (const name of ['ref', 'unref', 'setNoDelay', 'setKeepAlive']) {
  TLSSocket.prototype[name] = function (...args) {
    if (this[kInner] === null) return Socket.prototype[name].apply(this, args);
    this[kInner][name]?.(...args);
    return this;
  };
}

const certificates = (name) => required('certificates', `${name}() of tls.TLSSocket`);

/** Puts a socket on top of another stream. */
function adopt(socket, inner) {
  socket[kInner] = inner;
  socket.connecting = inner.connecting === true;
  Object.defineProperty(socket, '_names', {
    get: () => ({
      local: [inner.localAddress, inner.localPort, inner.localFamily],
      peer: [inner.remoteAddress, inner.remotePort, inner.remoteFamily],
    }),
    set() {},
    configurable: true,
  });
  inner.on('error', (error) => socket.destroy(error));
  inner.on('close', () => socket.destroy());
  // The program can still add its listeners.
  const start = () => {
    if (socket.destroyed) return;
    inner.on('data', (data) => {
      _refresh(socket);
      if (!socket.destroyed) decrypt(socket, data);
    });
    inner.on('end', () => {
      if (socket.destroyed) return;
      socket.push(null);
      socket.read(0);
    });
    inner.resume();
    if (!socket._isServer) decrypt(socket, undefined);
  };
  if (!socket.connecting) process.nextTick(start);
  else {
    inner.once('connect', () => {
      socket.connecting = false;
      socket.emit('connect');
      start();
    });
  }
}

/** Sends what is encrypted already. */
function deliver(socket, output, callback) {
  const inner = socket[kInner];
  if (inner === null) Socket.prototype._write.call(socket, output, undefined, callback);
  else {
    _refresh(socket);
    inner.write(output, callback);
  }
}

function stopReading(socket) {
  if (socket[kInner] === null) _stopReading(socket);
  else socket[kInner].pause();
}

function receive(data) {
  decrypt(this, data);
}

function encrypt(socket, data, isLast, callback) {
  // A socket that was refused is destroyed before it could send anything.
  if (socket.destroyed) {
    callback();
    return;
  }
  if (socket.secureConnecting) {
    socket.once('secure', () => encrypt(socket, data, isLast, callback));
    return;
  }
  const [output] = socket[kFilter](undefined, data, isLast);
  if (output === undefined) callback();
  else deliver(socket, output, callback);
}

/** The error of a handshake or a connection that failed. */
function failure(socket, code, message, data) {
  let [own, reason] = [code, message];
  if (!code.startsWith('ERR_SSL_')) {
    socket.authorizationError = code;
    return Object.assign(new Error(message), { code });
  }
  if (socket._isServer && data !== undefined && /^(GET |POST|HEAD|PUT )/.test(data.toString('latin1', 0, 4))) {
    [own, reason] = ['ERR_SSL_HTTP_REQUEST', 'http request'];
  }
  if (socket.writableLength > 0) {
    // What fails is what the program wrote.
    return Object.assign(new Error(`write EPROTO ${reason}\n`), { errno: -71, code: 'EPROTO', syscall: 'write' });
  }
  return Object.assign(new Error(reason), { library: 'SSL routines', reason, code: own });
}

/** Waits until it's known what a client asks for, and then for a callback of the program that chooses
 * the certificates and the protocol. */
function greet(socket, data) {
  const hello = socket[kHello];
  hello.chunks.push(data);
  if (hello.isChoosing) return;
  const wish = hello.read(data);
  if (wish === undefined) return;
  hello.isChoosing = true;
  stopReading(socket);
  hello.choose(socket, ...wish, (context, protocol) => {
    socket[kHello] = null;
    [socket[kFilter], socket[kAbout]] = checked(hello.accept(context?.identities, protocol, context?.ca, context?.more));
    for (const chunk of hello.chunks) {
      if (!socket.destroyed) decrypt(socket, chunk);
    }
    if (!socket.destroyed) socket._read();
  });
}

function decrypt(socket, data) {
  if (socket[kHello] !== null) {
    greet(socket, data);
    return;
  }
  socket[kOpen] = null;
  const [output, plain, isSecure, code, message, hasEnded, session, ...details] = socket[kFilter](data);
  if (session !== undefined) socket._session = session;
  const isNew = isSecure && socket.secureConnecting;
  if (isNew) {
    const [version, protocol, problem, name, reason] = details;
    socket._version = version;
    socket.alpnProtocol = protocol ?? false;
    socket.servername = (socket._isServer ? name : socket._sentName) ?? false;
    if (problem !== undefined) socket._problem = Object.assign(new Error(reason), { code: problem });
    if (socket._agrees?.() === false) return;
    socket.secureConnecting = false;
  }
  if (output !== undefined) {
    deliver(socket, output, (error) => {
      if (error) socket.destroy(error);
    });
  }
  if (code !== undefined) {
    socket.destroy(failure(socket, code, message, data));
    return;
  }
  if (isNew) socket.emit('secure');
  else if (session !== undefined && socket._tellsSessions) socket.emit('session', session);
  if (socket.destroyed) return;
  if (plain !== undefined) {
    const chunk = Buffer.from(plain.buffer, plain.byteOffset, plain.byteLength);
    if (socket[kPlain] !== null) socket[kPlain](chunk);
    else if (!socket.push(chunk)) stopReading(socket);
  }
  if (!hasEnded) return;
  // As in Node, what waits for the data runs before anything knows of the end.
  if (plain === undefined) finish(socket);
  else setImmediate(finish, socket);
}

function finish(socket) {
  if (socket.destroyed) return;
  socket.push(null);
  socket.read(0);
}
