// `tls.Server`: a server of `net` whose sockets are encrypted.

import { Server as NetServer } from 'net';
import { checkFunction, codedError, invalidArgumentType } from 'internal/errors';
import { provide } from 'internal/optional';
import { SecureContext, checked, contextOf, held, protocolsOf } from 'internal/tls/options';
import { TLSSocket, factories } from 'internal/tls/socket';
import { client_hello, server_context } from 'native:tls';

const { clearTimeout, setTimeout } = globalThis;

/** What nobody's protocol is, so that a client which asks for any is turned away. */
const NO_PROTOCOL = '\0';

/** The functions that accept connections and that add hosts. */
function serve(context, { requestCert, rejectUnauthorized, ALPNProtocols }) {
  const { ca, crl, groups, identities, more, prefersOwn, schemes, suites, versions } = context;
  const protocols = protocolsOf(ALPNProtocols);
  return checked(server_context(
    identities, ca, Boolean(requestCert), Boolean(rejectUnauthorized), protocols, ...versions, suites, prefersOwn,
    crl, schemes, groups, more,
  ));
}

/** Asks the callbacks of the program for the certificates and the protocol of a connection. */
function choose({ SNICallback, ALPNCallback }, socket, servername, protocols, done) {
  const finish = (context) => {
    if (!ALPNCallback || protocols === undefined) {
      done(context);
      return;
    }
    const protocol = ALPNCallback.call(socket, { servername: servername ?? false, protocols });
    if (protocol !== undefined && !protocols.includes(protocol)) {
      const message =
        `ALPN callback returned a value (${protocol}) that did not match any of the client's ` +
        `offered protocols (${protocols.join(', ')})`;
      throw codedError(TypeError, 'ERR_TLS_ALPN_CALLBACK_INVALID_RESULT', message);
    }
    done(context, protocol ?? NO_PROTOCOL);
  };
  const attempt = (action) => {
    try {
      action();
    } catch (error) {
      socket.destroy(error);
    }
  };
  if (!SNICallback || !servername) {
    attempt(finish);
    return;
  }
  let isOver = false;
  attempt(() => {
    SNICallback.call(socket, servername, (error, context) => {
      if (isOver) {
        socket.destroy(codedError(Error, 'ERR_MULTIPLE_CALLBACK', 'Callback called multiple times'));
        return;
      }
      isOver = true;
      if (error) socket.destroy(error);
      else if (!socket.destroyed) attempt(() => finish(context ? held(context) : undefined));
    });
  });
}

/** The functions of one connection, or what finds them out. */
function openSession(accept, callbacks) {
  if (!callbacks.SNICallback && !callbacks.ALPNCallback) return checked(accept());
  return { read: client_hello(), accept, choose: (...args) => choose(callbacks, ...args) };
}
factories.server = (options) => {
  checkCallbacks(options);
  const [accept] = serve(contextOf(options), options);
  return openSession(accept, options);
};

function checkCallbacks({ SNICallback, ALPNCallback, ALPNProtocols }) {
  if (ALPNCallback && ALPNProtocols) {
    throw codedError(
      TypeError,
      'ERR_TLS_ALPN_CALLBACK_WITH_PROTOCOLS',
      'The ALPNCallback and ALPNProtocols TLS options are mutually exclusive',
    );
  }
  if (SNICallback) checkFunction(SNICallback, 'options.SNICallback');
  if (ALPNCallback) checkFunction(ALPNCallback, 'options.ALPNCallback');
}

const connectionReset = () => Object.assign(new Error('socket hang up'), { code: 'ECONNRESET' });

/** Sets up a server for TLS, before the constructor of `net` runs. */
export function initialize(server, options) {
  checkCallbacks(options);
  server.requestCert = options.requestCert === true;
  server.rejectUnauthorized = options.rejectUnauthorized !== false;
  server.ALPNProtocols = options.ALPNProtocols;
  server.ALPNCallback = options.ALPNCallback;
  server._SNICallback = options.SNICallback;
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
    const context = new SecureContext({ ...options, honorCipherOrder: options.honorCipherOrder ?? true });
    for (const name of ['key', 'cert', 'ca', 'ciphers', 'passphrase', 'minVersion', 'maxVersion']) {
      this[name] = options[name] || undefined;
    }
    const [accept, add] = serve(held(context), this);
    this._accept = accept;
    this._addHost = add;
    for (const [name, { ca, identities, more }] of this._hosts) checked(add(name, identities, ca, more));
  },
  addContext(name, context) {
    if (!name) {
      throw codedError(
        Error,
        'ERR_TLS_REQUIRED_SERVER_NAME',
        '"servername" is required parameter for Server.addContext',
      );
    }
    const own = held(context instanceof SecureContext ? context : new SecureContext(context));
    checked(this._addHost(name, own.identities, own.ca, own.more));
    this._hosts.push([name, own]);
  },
  _createSocket(options) {
    const { requestCert, ca, ALPNCallback, _SNICallback: SNICallback } = this;
    const session = openSession(this._accept, { SNICallback, ALPNCallback });
    const socket = new TLSSocket(undefined, { ...options, session, isServer: true, requestCert, ca });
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
      if (requestCert) {
        socket.authorized = socket._problem === null;
        if (!socket.authorized) socket.authorizationError = socket._problem.code;
        if (!socket.authorized && this.rejectUnauthorized) {
          socket.destroy();
          return;
        }
      }
      isOver = true;
      this.emit('secureConnection', socket);
    });
    return socket;
  },
};

export function Server(options, listener) {
  if (!(this instanceof Server)) return new Server(options, listener);
  let [own, onConnection] = [options, listener];
  if (typeof options === 'function') [own, onConnection] = [{}, options];
  else if (options == null) own = {};
  else if (typeof options !== 'object') throw invalidArgumentType('options', 'of type object', options);
  NetServer.call(this, own);
  initialize(this, own);
  if (onConnection) this.on('secureConnection', onConnection);
}
Object.setPrototypeOf(Server.prototype, NetServer.prototype);
Object.setPrototypeOf(Server, NetServer);
Object.defineProperties(Server.prototype, Object.getOwnPropertyDescriptors(members));

provide('tlsServer', { Server, createServer: (options, listener) => new Server(options, listener) });
