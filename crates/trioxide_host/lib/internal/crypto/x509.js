// X509Certificate, the part of node:crypto that is about certificates.

import { Buffer } from 'buffer';
import { createPublicKey } from 'internal/crypto/asymmetric';
import { opensslError } from 'internal/crypto/common';
import { KeyObject } from 'internal/crypto/keys';
import { verify } from 'internal/crypto/signatures';
import {
  checkObject,
  checkString,
  codedError,
  invalidArgumentType,
  invalidArgumentValue,
} from 'internal/errors';
import { provide } from 'internal/optional';
import { canonicalIp, fromPem, isIssuedBy, read, toLegacy, toPem } from 'internal/x509';
import { inspect } from 'native:util';

/** The digests of signatures, by algorithm. */
const DIGESTS = {
  __proto__: null,
  '1.2.840.113549.1.1.4': 'md5',
  '1.2.840.113549.1.1.5': 'sha1',
  '1.2.840.113549.1.1.11': 'sha256',
  '1.2.840.113549.1.1.12': 'sha384',
  '1.2.840.113549.1.1.13': 'sha512',
  '1.2.840.113549.1.1.14': 'sha224',
  '1.2.840.10045.4.1': 'sha1',
  '1.2.840.10045.4.3.1': 'sha224',
  '1.2.840.10045.4.3.2': 'sha256',
  '1.2.840.10045.4.3.3': 'sha384',
  '1.2.840.10045.4.3.4': 'sha512',
  '1.3.101.112': null,
};
const SHOWN = [
  'subject', 'subjectAltName', 'issuer', 'infoAccess', 'validFrom', 'validTo', 'validFromDate', 'validToDate',
  'fingerprint', 'fingerprint256', 'fingerprint512', 'keyUsage', 'serialNumber',
];

function parsed(bytes) {
  const [der] = fromPem(bytes.toString('latin1'));
  const certificate = read(der ?? bytes);
  if (certificate !== undefined) return certificate;
  if (der === undefined) throw opensslError('0480006C', 'PEM routines', 'no start line');
  throw opensslError('068000A8', 'asn1 encoding routines', 'wrong tag');
}

function checkKey(key, type) {
  if (!(key instanceof KeyObject)) throw invalidArgumentType('pkey', 'an instance of KeyObject', key);
  if (key.type !== type) throw invalidArgumentValue('pkey', key);
}

const SUBJECT = ['default', 'always', 'never'];

const invalid = (message) => Object.assign(new TypeError(message), { code: 'ERR_INVALID_ARG_VALUE' });

function checkName(value, name) {
  checkString(value, name);
  if (value.includes('\0')) throw invalid('Invalid name');
}

function options(given = {}) {
  checkObject(given, 'options');
  const own = {
    subject: 'default',
    wildcards: true,
    partialWildcards: true,
    multiLabelWildcards: false,
    singleLabelSubdomains: false,
  };
  for (const [name, otherwise] of Object.entries(own)) {
    const value = given[name] === undefined ? otherwise : given[name];
    if (typeof value !== typeof otherwise) {
      throw invalidArgumentType(`options.${name}`, `of type ${typeof otherwise}`, value);
    }
    own[name] = value;
  }
  if (!SUBJECT.includes(own.subject)) throw invalidArgumentValue('options.subject', own.subject);
  return own;
}

/** The names of a certificate to check: those of a kind, or the subject's if there are none. */
function candidates({ names, subject: [, parts] }, kind, inSubject, when) {
  const values = (pairs, own) => pairs.filter((_, index) => index % 2 === 1 && pairs[index - 1] === own);
  const own = values(names, kind);
  const usesSubject = when === 'always' || (when === 'default' && own.length === 0);
  return usesSubject ? [...own, ...values(parts, inSubject)] : own;
}

/** Whether a host's name is one that a certificate has, by the rules of OpenSSL. */
function matches(pattern, host, { wildcards, partialWildcards, multiLabelWildcards, singleLabelSubdomains }) {
  const [own, name] = [pattern.toLowerCase(), host.toLowerCase()];
  if (name.startsWith('.') && name.length > 1) {
    // Any name in the domain.
    if (!own.endsWith(name) || own.length === name.length) return false;
    return !singleLabelSubdomains || !own.slice(0, -name.length).includes('.');
  }
  if (own === name) return true;
  const [label, ...rest] = own.split('.');
  const parts = label.split('*');
  if (!wildcards || parts.length !== 2 || rest.length < 2 || rest.includes('') || own.includes('*', label.length)) {
    return false;
  }
  const [before, after] = parts;
  if (label !== '*' && (!partialWildcards || label.startsWith('xn--'))) return false;
  const end = `${after}.${rest.join('.')}`;
  if (name.length < before.length + end.length || !name.startsWith(before) || !name.endsWith(end)) return false;
  const middle = name.slice(before.length, name.length - end.length);
  if (label === '*' && middle === '') return false;
  if (label !== '*' && name.startsWith('xn--')) return false;
  return (label === '*' && multiLabelWildcards ? /^[a-z\d.-]*$/ : /^[a-z\d-]*$/).test(middle);
}

export class X509Certificate {
  #own;
  #publicKey;

  constructor(buffer) {
    const bytes = typeof buffer === 'string' ? Buffer.from(buffer) : buffer;
    if (!ArrayBuffer.isView(bytes)) {
      throw invalidArgumentType('buffer', 'of type string or an instance of Buffer, TypedArray, or DataView', buffer);
    }
    this.#own = parsed(Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength));
  }

  [Symbol.for('nodejs.util.inspect.custom')](depth, given) {
    if (depth < 0) return this;
    const shown = Object.fromEntries(SHOWN.map((name) => [name, this[name]]));
    return `X509Certificate ${inspect(shown, { ...given, depth: given.depth == null ? null : given.depth - 1 })}`;
  }

  get subject() {
    return this.#own.subject[0];
  }

  get subjectAltName() {
    return this.#own.subjectAltName;
  }

  get issuer() {
    return this.#own.issuer[0];
  }

  get issuerCertificate() {
    return undefined;
  }

  get infoAccess() {
    return this.#own.infoAccess;
  }

  get validFrom() {
    return this.#own.validFrom;
  }

  get validTo() {
    return this.#own.validTo;
  }

  get validFromDate() {
    return new Date(this.#own.validFrom);
  }

  get validToDate() {
    return new Date(this.#own.validTo);
  }

  get fingerprint() {
    return this.#own.fingerprint;
  }

  get fingerprint256() {
    return this.#own.fingerprint256;
  }

  get fingerprint512() {
    return this.#own.fingerprint512;
  }

  get keyUsage() {
    return this.#own.keyUsage;
  }

  get serialNumber() {
    return this.#own.serialNumber;
  }

  get raw() {
    return this.#own.raw;
  }

  get publicKey() {
    this.#publicKey ??= createPublicKey({ key: this.#own.publicKey, format: 'der', type: 'spki' });
    return this.#publicKey;
  }

  get ca() {
    return this.#own.ca;
  }

  toString() {
    return toPem(this.#own.raw);
  }

  toJSON() {
    return this.toString();
  }

  toLegacyObject() {
    return toLegacy(this.#own);
  }

  checkHost(name, given) {
    checkName(name, 'name');
    const own = options(given);
    return candidates(this.#own, 'DNS', 'CN', own.subject).find((it) => matches(it, name, own));
  }

  checkEmail(email, given) {
    checkName(email, 'email');
    const { subject } = options(given);
    // Only the domain can be in any case.
    const split = (it) => [it.slice(0, it.lastIndexOf('@')), it.slice(it.lastIndexOf('@')).toLowerCase()];
    const [user, domain] = split(email);
    return candidates(this.#own, 'email', 'emailAddress', subject).some((it) => {
      const own = split(it);
      return own[0] === user && own[1] === domain;
    }) ? email : undefined;
  }

  checkIP(ip, given) {
    checkString(ip, 'ip');
    options(given);
    const own = canonicalIp(ip);
    if (own === undefined) throw invalid('Invalid IP');
    return candidates(this.#own, 'IP', '', 'never').includes(own) ? ip : undefined;
  }

  checkIssued(other) {
    if (!(other instanceof X509Certificate)) {
      throw invalidArgumentType('otherCert', 'an instance of X509Certificate', other);
    }
    return isIssuedBy(this.#own, other.#own);
  }

  checkPrivateKey(key) {
    checkKey(key, 'private');
    return createPublicKey(key).equals(this.publicKey);
  }

  verify(key) {
    checkKey(key, 'public');
    const { algorithm, signed, signature } = this.#own;
    if (algorithm === undefined) return false;
    if (!(algorithm in DIGESTS)) {
      const message = `Compiled programs can't verify signatures of the algorithm ${algorithm}`;
      throw codedError(Error, 'ERR_CRYPTO_UNSUPPORTED_OPERATION', message);
    }
    try {
      return verify(DIGESTS[algorithm], signed, key, signature);
    } catch {
      // The key is of another kind.
      return false;
    }
  }
}

provide('X509Certificate', X509Certificate);
