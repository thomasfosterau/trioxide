// The server of `node:https`. It is `node:http`'s, over TLS.

import { _serve, _serverMembers } from 'http';
import { Server as NetServer } from 'net';
import { invalidArgumentType } from 'internal/errors';
import { inherit } from 'internal/http/messages';
import { provide } from 'internal/optional';
import { initialize, members } from 'internal/tls/server';

function Server(options, listener) {
  if (!(this instanceof Server)) return new Server(options, listener);
  let own = options;
  let onRequest = listener;
  if (typeof options === 'function') [own, onRequest] = [{}, options];
  else if (options == null) own = {};
  else if (typeof options !== 'object') throw invalidArgumentType('options', 'of type object', options);
  NetServer.call(this, { noDelay: true, ...own });
  const { ALPNProtocols, ALPNCallback } = own;
  initialize(this, { ...own, ALPNProtocols: ALPNProtocols || (ALPNCallback ? undefined : ['http/1.1']) });
  _serve(this, own, 'secureConnection');
  if (onRequest) this.on('request', onRequest);
  this.on('tlsClientError', (error, socket) => {
    if (!this.emit('clientError', error, socket)) socket.destroy(error);
  });
}
inherit(Server, NetServer, members);
Object.defineProperties(Server.prototype, Object.getOwnPropertyDescriptors(_serverMembers));

function createServer(options, listener) {
  return new Server(options, listener);
}

provide('httpsServer', { Server, createServer });
