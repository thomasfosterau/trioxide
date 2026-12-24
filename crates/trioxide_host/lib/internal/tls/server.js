// `tls.Server`, for `node:https`: a server of `net` whose sockets are encrypted.

import { invalidArgumentType, codedError } from 'internal/errors';
import { TLSSocket } from 'internal/tls/socket';
import { checkSupported, checked, pem, versions } from 'internal/tls/options';
import { server_context } from 'native:tls';

const { clearTimeout, setTimeout } = globalThis;

/** Certificates and their keys in turn. There can be several, of different algorithms. */
function identities({ cert, key }) {
  if (!cert || !key) return [];
  const [certificates, keys] = [cert, key].map((it) => (Array.isArray(it) ? it : [it]));
  // Several certificates with one key are a chain.
  if (keys.length !== certificates.length) return [pem(certificates), pem(keys)];
  return certificates.flatMap((certificate, index) => {
    const own = keys[index];
    return [pem(certificate), pem(own?.pem ?? own)];
  });
}

const connectionReset = () => Object.assign(new Error('socket hang up'), { code: 'ECONNRESET' });

/** Sets up a server for TLS, before the constructor of `net` runs. */
export function initialize(server, options) {
  server.requestCert = options.requestCert === true;
  server.rejectUnauthorized = options.rejectUnauthorized !== false;
  server.ALPNProtocols = options.ALPNProtocols;
  server._handshakeTimeout = options.handshakeTimeout || 120_000;
  if (typeof server._handshakeTimeout !== 'number') {
    throw invalidArgumentType('options.handshakeTimeout', 'of type number', options.handshakeTimeout);
  }
  server._hosts = [];
  server.setSecureContext(options);
}

export const members = {
  setSecureContext(options) {
    if (options === null || typeof options !== 'object') {
      throw invalidArgumentType('options', 'of type object', options);
    }
    checkSupported(options);
    for (const name of ['key', 'cert', 'ca', 'minVersion', 'maxVersion']) this[name] = options[name] || undefined;
    const [accept, add] = checked(server_context(
      identities(options), pem(options.ca), this.requestCert, this.rejectUnauthorized, this.ALPNProtocols ?? [],
      ...versions(options),
    ));
    this._accept = accept;
    this._addHost = add;
    for (const [name, own] of this._hosts) checked(add(name, own));
  },
  addContext(name, context) {
    if (!name) {
      throw codedError(
        Error,
        'ERR_TLS_REQUIRED_SERVER_NAME',
        '"servername" is required parameter for Server.addContext',
      );
    }
    checkSupported(context);
    // They are those of the server.
    checkSupported(context, ['ca', 'minVersion', 'maxVersion']);
    const own = identities(context);
    checked(this._addHost(name, own));
    this._hosts.push([name, own]);
  },
  _createSocket(options) {
    const socket = new TLSSocket(options, this._accept(), true);
    socket._rejectUnauthorized = this.rejectUnauthorized;
    let isOver = false;
    const timer = setTimeout(() => {
      socket.destroy(codedError(Error, 'ERR_TLS_HANDSHAKE_TIMEOUT', 'TLS handshake timeout'));
    }, this._handshakeTimeout).unref();
    const fail = (error) => {
      if (isOver) return;
      isOver = true;
      this.emit('tlsClientError', error, socket);
    };
    socket.on('error', fail);
    socket.on('close', (hadError) => {
      clearTimeout(timer);
      if (!hadError) fail(connectionReset());
    });
    socket.on('end', () => {
      if (socket.secureConnecting) socket.destroy();
    });
    socket.once('secure', () => {
      clearTimeout(timer);
      if (!this.requestCert) {
        socket.authorized = false;
        socket.authorizationError = null;
      } else if (!socket.authorized && this.rejectUnauthorized) {
        socket.destroy();
        return;
      }
      isOver = true;
      this.emit('secureConnection', socket);
    });
    return socket;
  },
};
