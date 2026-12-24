// The options of TLS that both sides have.

import { codedError } from 'internal/errors';

/** What changes whom a connection trusts, so that ignoring it would be worse than an error. */
const UNSUPPORTED = [
  'ALPNCallback', 'SNICallback', 'checkServerIdentity', 'ciphers', 'clientCertEngine', 'crl', 'passphrase', 'pfx',
  'pskCallback', 'secureContext', 'secureProtocol', 'sigalgs', 'socket',
];
const VERSIONS = ['TLSv1', 'TLSv1.1', 'TLSv1.2', 'TLSv1.3'];

export function checkSupported(options, names = UNSUPPORTED) {
  for (const name of names) {
    if (options[name] == null) continue;
    throw codedError(
      Error,
      'ERR_FEATURE_UNAVAILABLE_ON_PLATFORM',
      `The TLS option "${name}" isn't supported by trioxide yet`,
    );
  }
}

/** Certificates or keys, which can be lists, as one text. */
export function pem(value) {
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

/** Whether TLS 1.2 and 1.3 can be used. */
export function versions(options) {
  const least = version(options, 'minVersion', 'TLSv1.2');
  const most = version(options, 'maxVersion', 'TLSv1.3');
  const both = [2, 3].map((index) => least <= index && index <= most);
  if (both.includes(true)) return both;
  throw codedError(Error, 'ERR_FEATURE_UNAVAILABLE_ON_PLATFORM', "TLS below 1.2 isn't supported by trioxide");
}

/** What the native side made of the options, unless it's a failure. */
export function checked(result) {
  if (!Array.isArray(result) || typeof result[0] !== 'string') return result;
  const [code, message] = result;
  throw Object.assign(new Error(message), { code });
}
