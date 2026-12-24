// Certificates, for `node:crypto` and `node:tls`.

import { Buffer } from 'buffer';
import { parse } from 'native:x509';

const PARTS = [
  'subject', 'issuer', 'subjectAltName', 'infoAccess', 'validFrom', 'validTo', 'serialNumber', 'fingerprint',
  'fingerprint256', 'fingerprint512', 'keyUsage', 'ca', 'key', 'publicKey', 'algorithm', 'signed', 'signature',
  'ownKey', 'issuerKey', 'signs', 'names',
];
const NIST = { __proto__: null, prime256v1: 'P-256', secp384r1: 'P-384', secp521r1: 'P-521' };

/** What is in a certificate in DER, by name, or `undefined`. */
export function read(der) {
  const parts = parse(der);
  if (parts === undefined) return undefined;
  const certificate = { raw: Buffer.from(der) };
  PARTS.forEach((name, index) => (certificate[name] = parts[index]));
  return certificate;
}

/** Kinds and values in turn as an object. What is there several times is a list. */
function group(pairs) {
  const groups = { __proto__: null };
  for (let index = 0; index < pairs.length; index += 2) {
    const [kind, value] = [pairs[index], pairs[index + 1]];
    if (!(kind in groups)) groups[kind] = value;
    else if (Array.isArray(groups[kind])) groups[kind].push(value);
    else groups[kind] = [groups[kind], value];
  }
  return groups;
}

function accessOf(text) {
  const access = { __proto__: null };
  for (const line of text.split('\n')) {
    const colon = line.indexOf(':');
    const [method, value] = [line.slice(0, colon), line.slice(colon + 1)];
    (access[method] ??= []).push(value.startsWith('"') ? JSON.parse(value) : value);
  }
  return access;
}

/** The object that `getPeerCertificate()` returns, with Node's names in its order. */
export function toLegacy(certificate) {
  const { subject, issuer, subjectAltName, infoAccess, key, keyUsage } = certificate;
  const legacy = { subject: group(subject[1]), issuer: group(issuer[1]) };
  if (subjectAltName !== undefined) legacy.subjectaltname = subjectAltName;
  if (infoAccess !== undefined) legacy.infoAccess = accessOf(infoAccess);
  legacy.ca = certificate.ca;
  if (key !== undefined) {
    const [bits, modulus, exponent, pubkey, curve] = key;
    if (modulus !== undefined) Object.assign(legacy, { modulus, bits, exponent, pubkey });
    else {
      Object.assign(legacy, { bits, pubkey, asn1Curve: curve });
      if (curve in NIST) legacy.nistCurve = NIST[curve];
    }
  }
  legacy.valid_from = certificate.validFrom;
  legacy.valid_to = certificate.validTo;
  for (const name of ['fingerprint', 'fingerprint256', 'fingerprint512']) legacy[name] = certificate[name];
  if (keyUsage !== undefined) legacy.ext_key_usage = keyUsage;
  legacy.serialNumber = certificate.serialNumber;
  legacy.raw = certificate.raw;
  return legacy;
}

/** Whether a certificate says that another one is its issuer's. The signature can still be wrong. */
export function isIssuedBy({ issuer, issuerKey }, { subject, ownKey, signs }) {
  return issuer[0] === subject[0] && signs && (!issuerKey || !ownKey || issuerKey.equals(ownKey));
}

/** The certificates in PEM, as DER. */
export function fromPem(text) {
  const found = text.matchAll(/-----BEGIN (?:X509 |TRUSTED )?CERTIFICATE-----([^]*?)-----END (?:X509 |TRUSTED )?CERTIFICATE-----/g);
  return [...found].map(([, body]) => Buffer.from(body, 'base64'));
}

export function toPem(der) {
  const lines = der.toString('base64').match(/.{1,64}/g).join('\n');
  return `-----BEGIN CERTIFICATE-----\n${lines}\n-----END CERTIFICATE-----\n`;
}

/** An IP address in the one way that certificates have it, or `undefined`. */
export function canonicalIp(text) {
  if (/^(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(?:\.(?!$)|$)){4}$/.test(text)) return text;
  const own = text.replace(/:(\d+)\.(\d+)\.(\d+)\.(\d+)$/, (_, ...bytes) => {
    const [a, b, c, d] = bytes.map(Number);
    return `:${((a << 8) | b).toString(16)}:${((c << 8) | d).toString(16)}`;
  });
  const halves = own.split('::').map((half) => (half === '' ? [] : half.split(':')));
  const count = halves.flat().length;
  if (halves.length > 2 || (halves.length === 2 ? count > 7 : count !== 8)) return undefined;
  if (!halves.flat().every((group) => /^[\da-f]{1,4}$/i.test(group))) return undefined;
  const [start, end = []] = halves;
  const groups = [...start, ...Array(8 - count).fill('0'), ...end];
  return groups.map((group) => parseInt(group, 16).toString(16).toUpperCase()).join(':');
}
