// The options of TLS that both sides have, and `tls.SecureContext`, which keeps them.

import { checkString, codedError, invalidArgumentType, invalidArgumentValue } from 'internal/errors';
import { provided, required } from 'internal/optional';
import { check } from 'native:tls';

/** What changes whom a connection trusts, so that ignoring it would be worse than an error. */
const UNSUPPORTED = ['clientCertEngine', 'privateKeyEngine', 'pskCallback', 'secureProtocol'];
const VERSIONS = ['TLSv1', 'TLSv1.1', 'TLSv1.2', 'TLSv1.3'];

export const unsupported = (what) =>
  codedError(Error, 'ERR_FEATURE_UNAVAILABLE_ON_PLATFORM', `${what} isn't supported by trioxide yet`);

/** The cipher suites in the order that Node prefers: their names in OpenSSL and in the standard. */
export const SUITES = [
  ['TLS_AES_256_GCM_SHA384', 'TLS_AES_256_GCM_SHA384'],
  ['TLS_CHACHA20_POLY1305_SHA256', 'TLS_CHACHA20_POLY1305_SHA256'],
  ['TLS_AES_128_GCM_SHA256', 'TLS_AES_128_GCM_SHA256'],
  ['ECDHE-RSA-AES128-GCM-SHA256', 'TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256'],
  ['ECDHE-ECDSA-AES128-GCM-SHA256', 'TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256'],
  ['ECDHE-RSA-AES256-GCM-SHA384', 'TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384'],
  ['ECDHE-ECDSA-AES256-GCM-SHA384', 'TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384'],
  ['ECDHE-ECDSA-CHACHA20-POLY1305', 'TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256'],
  ['ECDHE-RSA-CHACHA20-POLY1305', 'TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256'],
];
const isTls13 = (name) => name.startsWith('TLS_');

export const DEFAULT_CIPHERS =
  'TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:ECDHE-RSA-AES128-GCM-SHA256:' +
  'ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES256-GCM-SHA384:ECDHE-ECDSA-AES256-GCM-SHA384:' +
  'DHE-RSA-AES128-GCM-SHA256:ECDHE-RSA-AES128-SHA256:DHE-RSA-AES128-SHA256:ECDHE-RSA-AES256-SHA384:' +
  'DHE-RSA-AES256-SHA384:ECDHE-RSA-AES256-SHA256:DHE-RSA-AES256-SHA256:' +
  'HIGH:!aNULL:!eNULL:!EXPORT:!DES:!RC4:!MD5:!PSK:!SRP:!CAMELLIA';

/** The words for several suites in OpenSSL's cipher lists. What isn't here has none of ours. */
const GROUPS = {
  __proto__: null,
  ALL: () => true,
  COMPLEMENTOFALL: () => false,
  DEFAULT: () => true,
  HIGH: () => true,
  FIPS: (name) => !name.includes('CHACHA20'),
  'TLSv1.2': () => true,
  ECDHE: () => true,
  kECDHE: () => true,
  EECDH: () => true,
  kEECDH: () => true,
  aRSA: (name) => name.includes('RSA'),
  RSA: () => false,
  aECDSA: (name) => name.includes('ECDSA'),
  ECDSA: (name) => name.includes('ECDSA'),
  AES: (name) => name.includes('AES'),
  AES128: (name) => name.includes('AES128'),
  AES256: (name) => name.includes('AES256'),
  AESGCM: (name) => name.includes('GCM'),
  CHACHA20: (name) => name.includes('CHACHA20'),
  SHA256: () => false,
  SHA384: () => false,
};

/** The suites for TLS 1.2 that a list of OpenSSL's means, in its order. */
function choose(words) {
  let chosen = [];
  const removed = new Set();
  const all = SUITES.map(([name]) => name).filter((name) => !isTls13(name));
  for (const word of words) {
    const sign = /^[!+-]/.test(word) ? word[0] : '';
    const parts = word.slice(sign.length).split('+');
    const isMeant = (name) => parts.every((part) => (part in GROUPS ? GROUPS[part](name) : part === name));
    const meant = all.filter(isMeant);
    if (sign === '') chosen.push(...meant.filter((name) => !chosen.includes(name) && !removed.has(name)));
    else {
      const moved = chosen.filter((name) => meant.includes(name));
      chosen = chosen.filter((name) => !meant.includes(name));
      if (sign === '+') chosen.push(...moved);
      else if (sign === '!') meant.forEach((name) => removed.add(name));
    }
  }
  return chosen;
}

/** The standard names of the suites that `options.ciphers` allows. */
function suites(ciphers) {
  if (ciphers != null) checkString(ciphers, 'options.ciphers');
  const words = (ciphers || DEFAULT_CIPHERS).split(/[:, ]/).filter((word) => word !== '');
  const forTls13 = words.filter((word) => /^!?TLS_/.test(word));
  const others = words.filter((word) => !/^!?TLS_|^@/.test(word));
  if (forTls13.length === 0 && others.length === 0) {
    throw invalidArgumentValue('options.ciphers', words.length === 0 ? (ciphers || '').split(':') : words);
  }
  const names = SUITES.map(([name]) => name).filter(isTls13);
  const chosen = forTls13.length === 0 ? names : forTls13.filter((name) => names.includes(name));
  const own = choose(others);
  const noMatch = forTls13.length > 0 ? chosen.length === 0 : false;
  if (noMatch || (others.length > 0 && own.length === 0)) {
    const [library, reason] = ['SSL routines', 'no cipher match'];
    const message = `error:0A0000B9:${library}::${reason}`;
    throw Object.assign(new Error(message), { library, reason, code: 'ERR_SSL_NO_CIPHER_MATCH' });
  }
  const standard = new Map(SUITES);
  return [[...chosen, ...own].map((name) => standard.get(name)), others.length > 0];
}

/** The algorithms for signatures by their number, with their names in the standard and in OpenSSL. */
const SIGNATURES = new Map([
  ...[['sha256', 0x0403, 0x0804, 0x0401], ['sha384', 0x0503, 0x0805, 0x0501], ['sha512', 0x0603, 0x0806, 0x0601],
    ['sha224', 0x0303, undefined, 0x0301], ['sha1', 0x0203, undefined, 0x0201]].flatMap(([hash, ecdsa, pss, pkcs1]) => [
    [`ECDSA+${hash.toUpperCase()}`, ecdsa],
    [`RSA+${hash.toUpperCase()}`, pkcs1],
    [`rsa_pkcs1_${hash}`, pkcs1],
    ...(pss === undefined ? [] : [
      [`RSA-PSS+${hash.toUpperCase()}`, pss], [`PSS+${hash.toUpperCase()}`, pss], [`rsa_pss_rsae_${hash}`, pss],
      [`rsa_pss_pss_${hash}`, pss + 5],
    ]),
  ]),
  ['ecdsa_secp256r1_sha256', 0x0403], ['ecdsa_secp384r1_sha384', 0x0503], ['ecdsa_secp521r1_sha512', 0x0603],
  ['ed25519', 0x0807], ['ed448', 0x0808],
]);

/** The numbers of the algorithms that `options.sigalgs` allows. */
function schemes({ sigalgs }) {
  if (sigalgs == null) return undefined;
  checkString(sigalgs, 'options.sigalgs');
  if (sigalgs === '') throw invalidArgumentValue('options.sigalgs', sigalgs);
  return sigalgs.split(':').map((name) => {
    const number = SIGNATURES.get(name);
    if (number === undefined) throw new Error('error:00000000:lib(0)::reason(0)');
    return number;
  });
}

/** The groups for exchanging keys that there are, and those that OpenSSL has besides them. */
const CURVES = {
  __proto__: null,
  'p-256': 23, prime256v1: 23, secp256r1: 23, 'p-384': 24, secp384r1: 24, x25519: 29,
  'p-521': 0, secp521r1: 0, x448: 0, ffdhe2048: 0, ffdhe3072: 0, ffdhe4096: 0, ffdhe6144: 0, ffdhe8192: 0,
  x25519mlkem768: 0, secp256r1mlkem768: 0, secp384r1mlkem1024: 0,
};

/** The numbers of the groups that `options.ecdhCurve` allows. */
function groups({ ecdhCurve }) {
  if (ecdhCurve != null) checkString(ecdhCurve, 'options.ecdhCurve');
  if (!ecdhCurve || ecdhCurve === 'auto') return undefined;
  const numbers = ecdhCurve.split(':').map((name) => CURVES[name.toLowerCase()]);
  if (numbers.includes(undefined)) {
    throw codedError(Error, 'ERR_CRYPTO_OPERATION_FAILED', 'Failed to set ECDH curve');
  }
  const known = numbers.filter((it) => it !== 0);
  if (known.length === 0) throw unsupported(`The curve "${ecdhCurve}"`);
  return known;
}

export function checkSupported(options, names = UNSUPPORTED) {
  for (const name of names) {
    if (options[name] != null) throw unsupported(`The TLS option "${name}"`);
  }
}

function textOf(value, name) {
  if (typeof value === 'string') return value;
  if (ArrayBuffer.isView(value)) return Buffer.from(value.buffer, value.byteOffset, value.byteLength).toString();
  throw invalidArgumentType(name, 'of type string or an instance of Buffer, TypedArray, or DataView', value);
}

/** Certificates, which can be a list, as one text. */
function pem(value, name) {
  if (!value) return undefined;
  return Array.isArray(value) ? value.map((it) => textOf(it, name)).join('\n') : textOf(value, name);
}

/** What the files of `options.pfx` have, each a certificate with its key and the other certificates. */
function files({ pfx, passphrase }) {
  if (!pfx) return [];
  const open = required('pfx', 'The TLS option "pfx"');
  return (Array.isArray(pfx) ? pfx : [pfx]).map((it) => {
    const own = it?.buf || it;
    const secret = it?.passphrase || passphrase;
    if (secret != null && typeof secret !== 'string' && !ArrayBuffer.isView(secret)) {
      throw codedError(TypeError, 'ERR_INVALID_ARG_TYPE', 'Pass phrase must be a buffer');
    }
    if (typeof own !== 'string' && !ArrayBuffer.isView(own)) {
      throw codedError(Error, 'ERR_CRYPTO_OPERATION_FAILED', 'Unable to load PFX certificate');
    }
    const bytes = typeof own === 'string' ? Buffer.from(own) : Buffer.from(own.buffer, own.byteOffset, own.byteLength);
    return open(bytes, secret == null ? undefined : textOf(secret, 'options.passphrase'));
  });
}

/** A key without its encryption. */
function decrypted(key, passphrase) {
  if (passphrase == null || !key.includes('ENCRYPTED')) return key;
  checkString(passphrase, 'options.passphrase');
  // Whoever gives a passphrase names it, so the part is there.
  return provided('passphrase')(key, passphrase);
}

/** Certificates and their keys in turn. There can be several, of different algorithms. */
function identities({ cert, key, passphrase }) {
  if (!cert || !key) return [];
  const [certificates, keys] = [cert, key].map((it) => (Array.isArray(it) ? it : [it]));
  const texts = keys.map((own) =>
    decrypted(textOf(own?.pem ?? own, 'options.key'), own?.passphrase ?? passphrase),
  );
  // Several certificates with one key are a chain.
  if (texts.length !== certificates.length) return [pem(certificates, 'options.cert'), texts.join('\n')];
  return certificates.flatMap((certificate, index) => [pem(certificate, 'options.cert'), texts[index]]);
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
function versions(options, hasOldSuites) {
  const least = version(options, 'minVersion', 'TLSv1.2');
  const most = version(options, 'maxVersion', 'TLSv1.3');
  const both = [2, 3].map((index) => least <= index && index <= most);
  if (both[1] && !hasOldSuites) both[0] = false;
  if (both.includes(true)) return both;
  throw codedError(Error, 'ERR_FEATURE_UNAVAILABLE_ON_PLATFORM', "TLS below 1.2 isn't supported by trioxide");
}

/** What the native side made of the options, unless it's a failure. */
export function checked(result) {
  if (!Array.isArray(result) || typeof result[0] !== 'string') return result;
  const [code, message] = result;
  throw Object.assign(new Error(message), { code });
}

const kContext = Symbol('kContext');

/** The certificates and the settings of several connections, checked and ready for the native side. */
export class SecureContext {
  constructor(options) {
    if (options === null || typeof options !== 'object') {
      throw invalidArgumentType('options', 'of type object', options);
    }
    checkSupported(options);
    const opened = files(options);
    const [names, hasOldSuites] = suites(options.ciphers);
    this.context = {};
    const own = {
      versions: versions(options, hasOldSuites),
      suites: names,
      ca: pem(options.ca, 'options.ca'),
      crl: pem(options.crl, 'options.crl'),
      schemes: schemes(options),
      groups: groups(options),
      identities: [...identities(options), ...opened.flatMap(({ identity }) => identity)],
      // Authorities besides those of `ca` or, without it, the usual ones.
      more: opened.flatMap(({ others }) => others).join('\n') || undefined,
      prefersOwn: Boolean(options.honorCipherOrder),
    };
    checked(check(own.identities, own.ca, own.crl));
    for (const owner of [this, this.context]) Object.defineProperty(owner, kContext, { value: own });
  }
}

export const createSecureContext = (options) => new SecureContext(options || {});

/** What a SecureContext, or its `context`, keeps. */
export function held(context) {
  const own = context?.[kContext];
  if (own !== undefined) return own;
  throw codedError(TypeError, 'ERR_TLS_INVALID_CONTEXT', 'context must be a SecureContext');
}

/** The settings that some options have, which can be in a context already. */
export const contextOf = (options) => held(options.secureContext || createSecureContext(options));

/** `ALPNProtocols` as a list, whatever it is given as. */
export function protocolsOf(protocols) {
  if (Array.isArray(protocols)) return protocols.map(String);
  if (!ArrayBuffer.isView(protocols)) return [];
  const bytes = Buffer.from(protocols.buffer, protocols.byteOffset, protocols.byteLength);
  const list = [];
  for (let start = 0; start < bytes.length; start += bytes[start] + 1) {
    list.push(bytes.toString('latin1', start + 1, start + 1 + bytes[start]));
  }
  return list;
}
