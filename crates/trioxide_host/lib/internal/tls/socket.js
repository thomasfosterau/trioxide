// `tls.TLSSocket`, for `node:https`: a socket whose data goes through a filter that encrypts and
// decrypts it.

import { Socket, _stopReading, kConsume } from 'net';

const kFilter = Symbol('kFilter');
const kPlain = Symbol('kPlain');

export class TLSSocket extends Socket {
  constructor(options, filter, isServer = false) {
    super(options);
    this[kFilter] = filter;
    this[kPlain] = null;
    this.encrypted = true;
    this.authorized = false;
    this.authorizationError = null;
    this.alpnProtocol = null;
    this.servername = null;
    this.secureConnecting = true;
    this._isServer = isServer;
    this._version = null;
  }

  // `net` gives what arrives to this function, and `node:http` sets the one that gets the rest.
  get [kConsume]() {
    return receive;
  }

  set [kConsume](consume) {
    this[kPlain] = consume;
  }

  _startHandshake() {
    decrypt(this, undefined);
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
      else super._final(callback);
    });
  }

  getProtocol() {
    return this._version;
  }
}

function receive(data) {
  decrypt(this, data);
}

function encrypt(socket, data, isLast, callback) {
  if (socket.secureConnecting) {
    if (socket.destroyed) callback();
    else socket.once('secure', () => encrypt(socket, data, isLast, callback));
    return;
  }
  const [output] = socket[kFilter](undefined, data, isLast);
  if (output === undefined) callback();
  else Socket.prototype._write.call(socket, output, undefined, callback);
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

function decrypt(socket, data) {
  const [output, plain, isSecure, code, message, hasEnded, version, protocol, problem, name] = socket[kFilter](data);
  if (output !== undefined) {
    Socket.prototype._write.call(socket, output, undefined, (error) => {
      if (error) socket.destroy(error);
    });
  }
  if (code !== undefined) {
    socket.destroy(failure(socket, code, message, data));
    return;
  }
  if (isSecure && socket.secureConnecting) {
    socket.secureConnecting = false;
    socket._version = version;
    socket.alpnProtocol = protocol ?? false;
    if (socket._isServer) socket.servername = name ?? false;
    socket.authorized = problem === undefined;
    if (problem !== undefined) socket.authorizationError = problem;
    socket.emit('secure');
  }
  if (socket.destroyed) return;
  if (plain !== undefined) {
    const chunk = Buffer.from(plain.buffer, plain.byteOffset, plain.byteLength);
    if (socket[kPlain] !== null) socket[kPlain](chunk);
    else if (!socket.push(chunk)) _stopReading(socket);
  }
  if (hasEnded && !socket.destroyed) {
    socket.push(null);
    socket.read(0);
  }
}
