// The servers of `node:http2` with TLS, which can also speak HTTP/1 with those that ask for it.

import { _serve, _serverMembers } from 'http';
import { Server as NetServer } from 'net';
import { inherit } from 'internal/http/messages';
import { checkedOptions, initialize, kOptions, serve, serverMembers } from 'internal/http2/server';
import { provide } from 'internal/optional';
import { Server as SecureServer, initialize as initializeSecurity } from 'internal/tls/server';

const REFUSAL =
  'HTTP/1.0 403 Forbidden\r\n' +
  'Content-Type: text/plain\r\n\r\n' +
  'Missing ALPN Protocol, expected `h2` to be available.\n' +
  'If this is a HTTP request: The server was not configured with the `allowHTTP1` option or a ' +
  'listener for the `unknownProtocol` event.\n';

const { clearTimeout, setTimeout } = globalThis;

/** The event of a connection that speaks HTTP/1. */
const kHttp1 = Symbol('kHttp1');

function onConnection(socket) {
  const { allowHTTP1, unknownProtocolTimeout } = this[kOptions];
  if (socket.alpnProtocol !== false && socket.alpnProtocol !== 'http/1.1') {
    serve(this, socket);
    return;
  }
  if (allowHTTP1 === true) {
    this.emit(kHttp1, socket);
    return;
  }
  if (this.emit('unknownProtocol', socket)) return;
  const timer = setTimeout(() => socket.destroy(), unknownProtocolTimeout).unref();
  socket.once('close', () => clearTimeout(timer));
  socket.end(REFUSAL);
}

function Http2SecureServer(given, onRequest) {
  const options = checkedOptions(given);
  if (!options.ALPNCallback) options.ALPNProtocols = options.allowHTTP1 === true ? ['h2', 'http/1.1'] : ['h2'];
  NetServer.call(this, options);
  initializeSecurity(this, options);
  this.on('secureConnection', onConnection);
  if (options.allowHTTP1 === true) {
    const { Http1IncomingMessage: IncomingMessage, Http1ServerResponse: ServerResponse } = options;
    _serve(this, { ...options, IncomingMessage, ServerResponse }, kHttp1);
  }
  initialize(this, options, onRequest);
  this.on('tlsClientError', (error, socket) => {
    if (!this.emit('clientError', error, socket)) socket.destroy(error);
  });
}
inherit(Http2SecureServer, SecureServer, {
  close(...args) {
    const { close } = this[kOptions].allowHTTP1 === true ? _serverMembers : NetServer.prototype;
    return close.apply(this, args);
  },
  closeIdleConnections() {
    if (this[kOptions].allowHTTP1 === true) _serverMembers.closeIdleConnections.call(this);
  },
});
Object.defineProperties(Http2SecureServer.prototype, Object.getOwnPropertyDescriptors(serverMembers));

provide('http2SecureServer', {
  createSecureServer: (options, onRequest) => new Http2SecureServer(options, onRequest),
});
