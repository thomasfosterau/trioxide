// The client's side of `tls.TLSSocket`, for `node:https`: a socket whose data goes through a
// filter that encrypts and decrypts it.

import { Socket, _stopReading, kConsume } from 'net';
import { codedError } from 'internal/errors';
import { client_socket } from 'native:tls';

const kFilter = Symbol('kFilter');
const kPlain = Symbol('kPlain');

/** What changes whom a connection trusts, so that ignoring it would be worse than an error. */
const UNSUPPORTED = [
  'checkServerIdentity', 'ciphers', 'clientCertEngine', 'crl', 'passphrase', 'pfx', 'pskCallback',
  'secureContext', 'secureProtocol', 'sigalgs', 'socket',
];
const VERSIONS = ['TLSv1', 'TLSv1.1', 'TLSv1.2', 'TLSv1.3'];

/** Certificates or keys, which can be lists, as one text. */
function pem(value) {
  if (value == null || value === false || value === '') return undefined;
  const one = (it) => (typeof it === 'string' ? it : Buffer.from(it.buffer ?? it, it.byteOffset, it.byteLength).toString());
  return Array.isArray(value) ? value.map(one).join('\n') : one(value);
}

function version(options, name, otherwise) {
  const index = VERSIONS.indexOf(options[name] || otherwise);
  if (index !== -1) return index;
  throw codedError(
    TypeError,
    'ERR_TLS_INVALID_PROTOCOL_VERSION',
    `${JSON.stringify(options[name])} is not a valid ${name === 'minVersion' ? 'minimum' : 'maximum'} TLS protocol version`,
  );
}

function createFilter(options, host, rejects) {
  for (const name of UNSUPPORTED) {
    if (options[name] == null) continue;
    throw codedError(
      Error,
      'ERR_FEATURE_UNAVAILABLE_ON_PLATFORM',
      `The TLS option "${name}" isn't supported by trioxide yet`,
    );
  }
  const least = version(options, 'minVersion', 'TLSv1.2');
  const most = version(options, 'maxVersion', 'TLSv1.3');
  const has = (index) => least <= index && index <= most;
  if (!has(2) && !has(3)) {
    throw codedError(Error, 'ERR_FEATURE_UNAVAILABLE_ON_PLATFORM', "TLS below 1.2 isn't supported by trioxide");
  }
  const protocols = Array.isArray(options.ALPNProtocols) ? options.ALPNProtocols : [];
  const filter = client_socket(
    host, pem(options.ca), !rejects, protocols, pem(options.cert), pem(options.key), has(2), has(3),
  );
  if (!Array.isArray(filter)) return filter;
  const [code, message] = filter;
  throw Object.assign(new Error(message), { code });
}

export class TLSSocket extends Socket {
  constructor(options) {
    const { allowHalfOpen, highWaterMark, signal } = options;
    super({ allowHalfOpen, highWaterMark, signal });
    const host = options.servername || options.host || 'localhost';
    const rejects = options.rejectUnauthorized !== false && process.env.NODE_TLS_REJECT_UNAUTHORIZED !== '0';
    this[kFilter] = createFilter(options, host, rejects);
    this[kPlain] = null;
    this.encrypted = true;
    this.authorized = false;
    this.authorizationError = null;
    this.alpnProtocol = null;
    this.servername = null;
    this.secureConnecting = true;
    this._rejectUnauthorized = rejects;
    this._version = null;
    this.once('connect', () => decrypt(this, undefined));
    this.on('end', () => {
      if (!this.secureConnecting || this._hadError) return;
      this._hadError = true;
      const message = 'Client network socket disconnected before secure TLS connection was established';
      const { path, port, localAddress } = options;
      this.destroy(Object.assign(new Error(message), {
        code: 'ECONNRESET', path, host: options.host, port, localAddress,
      }));
    });
  }

  // `net` gives what arrives to this function, and `node:http` sets the one that gets the rest.
  get [kConsume]() {
    return receive;
  }

  set [kConsume](consume) {
    this[kPlain] = consume;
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
    else socket.once('secureConnect', () => encrypt(socket, data, isLast, callback));
    return;
  }
  const [output] = socket[kFilter](undefined, data, isLast);
  if (output === undefined) callback();
  else Socket.prototype._write.call(socket, output, undefined, callback);
}

function decrypt(socket, data) {
  const [output, plain, isSecure, code, message, version, protocol, problem] = socket[kFilter](data);
  if (output !== undefined) {
    Socket.prototype._write.call(socket, output, undefined, (error) => {
      if (error) socket.destroy(error);
    });
  }
  if (code !== undefined) {
    let error = Object.assign(new Error(message), { code });
    if (code.startsWith('ERR_SSL_') && socket.writableLength > 0) {
      // What fails is what the program wrote.
      error = Object.assign(new Error(`write EPROTO ${message}\n`), { errno: -71, code: 'EPROTO', syscall: 'write' });
    } else if (code.startsWith('ERR_SSL_')) Object.assign(error, { library: 'SSL routines', reason: message });
    else socket.authorizationError = code;
    socket.destroy(error);
    return;
  }
  if (isSecure && socket.secureConnecting) {
    socket.secureConnecting = false;
    socket._version = version;
    socket.alpnProtocol = protocol ?? false;
    socket.authorized = problem === undefined;
    if (problem !== undefined) socket.authorizationError = problem;
    socket.emit('secureConnect');
  }
  if (plain === undefined || socket.destroyed) return;
  const chunk = Buffer.from(plain.buffer, plain.byteOffset, plain.byteLength);
  if (socket[kPlain] !== null) socket[kPlain](chunk);
  else if (!socket.push(chunk)) _stopReading(socket);
}

export function connect(options) {
  const socket = new TLSSocket(options);
  if (options.timeout) socket.setTimeout(options.timeout);
  return socket.connect(options);
}
