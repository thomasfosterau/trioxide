// What the parts of node:crypto share.

import { Buffer } from 'buffer';
import { checkString, codedError, invalidArgumentType, invalidArgumentValue } from 'internal/errors';

/** What Hash, Hmac and the ciphers extend: a Transform, if the program uses streams. */
export { provided } from 'internal/optional';

export const isBuffer = (value) =>
  value instanceof ArrayBuffer || (typeof SharedArrayBuffer === 'function' && value instanceof SharedArrayBuffer);

/** A string's bytes, or those that a value already is. */
export function toBytes(value, name, encoding) {
  if (ArrayBuffer.isView(value) || isBuffer(value)) return value;
  if (typeof value === 'string') return Buffer.from(value, encoding === 'buffer' ? 'utf8' : encoding);
  const expected = 'of type string or an instance of ArrayBuffer, Buffer, TypedArray, or DataView';
  throw invalidArgumentType(name, expected, value);
}

/** The bytes of a chunk of data, whose encoding is UTF-8 if it isn't a known one. */
export function toChunk(data, encoding, name = 'data') {
  if (ArrayBuffer.isView(data)) return data;
  if (typeof data !== 'string') {
    const expected = 'of type string or an instance of Buffer, TypedArray, or DataView';
    throw invalidArgumentType(name, expected, data);
  }
  if (!Buffer.isEncoding(encoding)) return Buffer.from(data);
  if (data.length % 2 !== 0 && `${encoding}`.toLowerCase() === 'hex') {
    throw invalidArgumentValue('encoding', encoding, `is invalid for data of length ${data.length}`);
  }
  return Buffer.from(data, encoding);
}

export function stringOption(options, key) {
  const value = options?.[key];
  if (value != null) checkString(value, `options.${key}`);
  return value;
}

/** What the codes of some libraries of OpenSSL's start with. */
const LIBRARIES = {
  __proto__: null,
  'Diffie-Hellman routines': 'DH_',
  'PEM routines': 'PEM_',
  'asn1 encoding routines': 'ASN1_',
  'common libcrypto routines': 'CRYPTO_',
  'digital envelope routines': 'EVP_',
  'rsa routines': 'RSA_',
};

/** An error of OpenSSL's, which Node passes on. */
export function opensslError(number, library, reason) {
  const code = `ERR_OSSL_${LIBRARIES[library] ?? ''}${reason.replaceAll(' ', '_').toUpperCase()}`;
  const error = new Error(`error:${number}:${library}::${reason}`);
  return Object.assign(error, { library, reason, code });
}

export const invalidState = (name) =>
  codedError(Error, 'ERR_CRYPTO_INVALID_STATE', name ? `Invalid state for operation ${name}` : 'Invalid state');
