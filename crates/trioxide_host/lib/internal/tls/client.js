// `tls.connect`, for `node:https`.

import { TLSSocket } from 'internal/tls/socket';
import { checkSupported, checked, pem, versions } from 'internal/tls/options';
import { client_socket } from 'native:tls';

function createFilter(options, rejects) {
  checkSupported(options);
  const host = options.servername || options.host || 'localhost';
  const protocols = Array.isArray(options.ALPNProtocols) ? options.ALPNProtocols : [];
  const [hasTls12, hasTls13] = versions(options);
  return checked(client_socket(
    host, pem(options.ca), !rejects, protocols, pem(options.cert), pem(options.key), hasTls12, hasTls13,
  ));
}

export function connect(options) {
  const rejects = options.rejectUnauthorized !== false && process.env.NODE_TLS_REJECT_UNAUTHORIZED !== '0';
  const { allowHalfOpen, highWaterMark, signal } = options;
  const socket = new TLSSocket({ allowHalfOpen, highWaterMark, signal }, createFilter(options, rejects));
  socket._rejectUnauthorized = rejects;
  socket.once('connect', () => socket._startHandshake());
  socket.once('secure', () => socket.emit('secureConnect'));
  socket.on('end', () => {
    if (!socket.secureConnecting || socket._hadError) return;
    socket._hadError = true;
    const message = 'Client network socket disconnected before secure TLS connection was established';
    const { path, host, port, localAddress } = options;
    socket.destroy(Object.assign(new Error(message), { code: 'ECONNRESET', path, host, port, localAddress }));
  });
  if (options.timeout) socket.setTimeout(options.timeout);
  return socket.connect(options);
}
