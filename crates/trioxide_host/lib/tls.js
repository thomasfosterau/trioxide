// node:tls. The server is in `internal/tls/server`, and what certificates say in
// `internal/tls/certificates`, for the programs that name them.

import { checkString, invalidArgumentValue } from 'internal/errors';
import { provided, required } from 'internal/optional';
import { connect } from 'internal/tls/client';
import { DEFAULT_CIPHERS, SUITES, SecureContext, createSecureContext, unsupported } from 'internal/tls/options';
import { TLSSocket } from 'internal/tls/socket';

const CLIENT_RENEG_LIMIT = 3;
const CLIENT_RENEG_WINDOW = 600;
const DEFAULT_ECDH_CURVE = 'auto';
const DEFAULT_MIN_VERSION = 'TLSv1.2';
const DEFAULT_MAX_VERSION = 'TLSv1.3';

const missing = (part, name) =>
  function () {
    return required(part, `tls.${name}`);
  };

const { Server, createServer } = provided('tlsServer') ?? {
  Server: missing('tlsServer', 'Server'),
  createServer: missing('tlsServer', 'createServer'),
};
const checkServerIdentity =
  provided('certificates')?.checkServerIdentity ?? missing('certificates', 'checkServerIdentity');

const getCiphers = () => SUITES.map(([name]) => name.toLowerCase()).sort();

/** Mozilla's authorities, or those that the user adds with `NODE_EXTRA_CA_CERTS`. */
const roots = () => required('rootCertificates', 'tls.rootCertificates');
const rootCertificates = provided('rootCertificates')?.bundled;

function getCACertificates(type = 'default') {
  checkString(type, 'type');
  const { bundled, extra } = roots();
  if (type === 'default') return Object.freeze([...bundled, ...extra()]);
  if (type === 'bundled') return bundled;
  if (type === 'extra') return extra();
  if (type === 'system') throw unsupported("tls.getCACertificates('system')");
  throw invalidArgumentValue('type', type);
}

function setDefaultCACertificates() {
  throw unsupported('tls.setDefaultCACertificates()');
}

/** Sets `out.ALPNProtocols` to protocols as TLS has them, each after its length. */
function convertALPNProtocols(protocols, out) {
  if (Array.isArray(protocols)) {
    out.ALPNProtocols = Buffer.concat(
      protocols.flatMap((it) => {
        const name = Buffer.from(it);
        if (name.length > 255) throw invalidArgumentValue('protocols', it, 'is too long');
        return [Buffer.from([name.length]), name];
      }),
    );
  } else if (ArrayBuffer.isView(protocols)) {
    const { buffer, byteOffset, byteLength } = protocols;
    out.ALPNProtocols = Buffer.from(Buffer.from(buffer, byteOffset, byteLength));
  }
}

export {
  CLIENT_RENEG_LIMIT,
  CLIENT_RENEG_WINDOW,
  DEFAULT_CIPHERS,
  DEFAULT_ECDH_CURVE,
  DEFAULT_MAX_VERSION,
  DEFAULT_MIN_VERSION,
  SecureContext,
  Server,
  TLSSocket,
  checkServerIdentity,
  connect,
  convertALPNProtocols,
  createSecureContext,
  createServer,
  getCACertificates,
  getCiphers,
  rootCertificates,
  setDefaultCACertificates,
};

export default {
  CLIENT_RENEG_LIMIT,
  CLIENT_RENEG_WINDOW,
  DEFAULT_CIPHERS,
  DEFAULT_ECDH_CURVE,
  DEFAULT_MIN_VERSION,
  DEFAULT_MAX_VERSION,
  getCiphers,
  rootCertificates,
  getCACertificates,
  setDefaultCACertificates,
  convertALPNProtocols,
  checkServerIdentity,
  createSecureContext,
  SecureContext,
  TLSSocket,
  Server,
  createServer,
  connect,
};
