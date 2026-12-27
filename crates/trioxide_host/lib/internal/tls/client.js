// `tls.connect`.

import { _normalize } from 'internal/net';
import { checkFunction, codedError } from 'internal/errors';
import { provided } from 'internal/optional';
import { contextOf, checked, protocolsOf } from 'internal/tls/options';
import { TLSSocket, factories } from 'internal/tls/socket';
import { client_socket } from 'native:tls';

const hostOf = ({ servername, host, socket }) => servername || host || socket?._host || 'localhost';

function sessionOf(session) {
  if (session == null || ArrayBuffer.isView(session)) return session ?? undefined;
  if (typeof session === 'string') return Buffer.from(session, 'latin1');
  throw codedError(TypeError, 'ERR_INVALID_ARG_TYPE', 'Session must be a buffer');
}

/** The functions of a connection to a server. */
function openSession(options, checksName) {
  const { ca, crl, groups, identities: [cert, key], more, schemes, suites, versions } = contextOf(options);
  const protocols = protocolsOf(options.ALPNProtocols);
  return checked(client_socket(
    hostOf(options), ca, protocols, cert, key, ...versions, checksName, suites, Boolean(options.servername),
    crl, schemes, groups, more, sessionOf(options.session),
  ));
}
factories.client = (options) => openSession(options, true);

export function connect(...args) {
  const [first, callback] = _normalize(args);
  const more = args.slice(1).find((it) => it !== null && typeof it === 'object');
  const options = { ...first, ...more };
  const { allowHalfOpen, checkServerIdentity, highWaterMark, signal } = options;
  if (checkServerIdentity !== undefined) checkFunction(checkServerIdentity, 'options.checkServerIdentity');
  const isOwnCheck =
    checkServerIdentity !== undefined && checkServerIdentity !== provided('certificates')?.checkServerIdentity;
  const rejects = options.rejectUnauthorized !== false && process.env.NODE_TLS_REJECT_UNAUTHORIZED !== '0';
  const open = (changes) => openSession({ ...options, ...changes }, !isOwnCheck);
  const socket = new TLSSocket(options.socket, { allowHalfOpen, highWaterMark, signal, open, ca: options.ca });
  socket._rejectUnauthorized = rejects;
  socket._sentName = options.servername || undefined;
  if (callback !== null) socket.once('secureConnect', callback);
  // The server gets the end of the handshake only if this side agrees to the connection.
  socket._agrees = () => {
    let error = socket._problem;
    if (isOwnCheck && error === null) {
      try {
        error = checkServerIdentity(hostOf(options), socket.getPeerCertificate(true));
      } catch (thrown) {
        socket.destroy(thrown);
        return false;
      }
    }
    socket.authorized = !error;
    if (error) {
      socket.authorizationError = error.code || error.message;
      if (rejects) socket.destroy(error);
    }
    return !socket.destroyed;
  };
  socket.once('secure', () => {
    socket.emit('secureConnect');
    socket._tellsSessions = true;
    if (socket._session !== undefined) socket.emit('session', socket._session);
  });
  socket.prependListener('end', () => {
    if (!socket.secureConnecting || socket._hadError) return;
    socket._hadError = true;
    const message = 'Client network socket disconnected before secure TLS connection was established';
    const { path, host, port, localAddress } = options;
    socket.destroy(Object.assign(new Error(message), { code: 'ECONNRESET', path, host, port, localAddress }));
  });
  if (options.socket) return socket;
  if (options.timeout) socket.setTimeout(options.timeout);
  return socket.connect(options);
}
