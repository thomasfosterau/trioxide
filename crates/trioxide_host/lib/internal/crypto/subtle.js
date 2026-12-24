// `crypto.subtle` (https://w3c.github.io/webcrypto), with the algorithms that have a secret key.
// The messages of errors are Node's.

import { Buffer } from 'buffer';
import { createCryptoKey, cryptoKeySlots } from 'internal/crypto/key';
import {
  convertAlgorithmIdentifier,
  convertBufferSource,
  convertJsonWebKey,
  convertKey,
  convertKeyFormat,
  convertKeyUsages,
  convertUnsignedLong,
  normalize,
  requireArguments,
} from 'internal/crypto/webidl';
import { provide } from 'internal/optional';
import { defineInterface, illegalConstructor, invalidThis } from 'internal/streams/common';
import { aes, digest, fill_random, hkdf, hmac, pbkdf2 } from 'native:crypto';

const failure = (message, name) => new DOMException(message, name);

/** What a native function calls back with, which is nothing if it fails. */
function job(start) {
  return new Promise((resolve, reject) => {
    start((bytes) => {
      if (bytes !== undefined) resolve(bytes);
      else reject(failure('The operation failed for an operation-specific reason', 'OperationError'));
    });
  });
}

const HASHES = {
  __proto__: null,
  'SHA-1': { block: 512, jwk: 'HS1' },
  'SHA-256': { block: 512, jwk: 'HS256' },
  'SHA-384': { block: 1024, jwk: 'HS384' },
  'SHA-512': { block: 1024, jwk: 'HS512' },
};

// Keys

function checkUsages(usages, allowed, message) {
  if (usages.some((usage) => !allowed.includes(usage))) throw failure(message, 'SyntaxError');
}

function secretKey(key, algorithm, usages, extractable) {
  return createCryptoKey({ type: 'secret', extractable, algorithm, usages, key });
}

function randomKey(bits) {
  const key = new Uint8Array(bits / 8);
  fill_random(key);
  return key;
}

const bytesOf = (data) =>
  ArrayBuffer.isView(data)
    ? new Uint8Array(data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength))
    : new Uint8Array(data.slice(0));

/** The key of a JSON Web Key, which `algorithmName` has to be right for, given its length. */
function fromJwk(jwk, usages, extractable, use, algorithmName) {
  if (!jwk.kty) throw failure('Invalid keyData', 'DataError');
  if (jwk.kty !== 'oct') throw failure('Invalid JWK "kty" Parameter', 'DataError');
  if (usages.length > 0 && jwk.use !== undefined && jwk.use !== use) {
    throw failure('Invalid JWK "use" Parameter', 'DataError');
  }
  if (jwk.key_ops !== undefined) {
    if (new Set(jwk.key_ops).size < jwk.key_ops.length) throw failure('Duplicate key operation', 'DataError');
    if (usages.some((usage) => !jwk.key_ops.includes(usage))) {
      throw failure('Key operations and usage mismatch', 'DataError');
    }
  }
  if (jwk.ext === false && extractable) {
    throw failure('JWK "ext" Parameter and extractable mismatch', 'DataError');
  }
  if (jwk.k === undefined) throw failure('Invalid keyData', 'DataError');
  const key = decodeUrl(jwk.k);
  if (jwk.alg !== undefined && jwk.alg !== algorithmName(key.length * 8)) {
    throw failure('JWK "alg" does not match the requested algorithm', 'DataError');
  }
  return key;
}

const AES_NAMES = { __proto__: null, 'AES-CBC': 'CBC', 'AES-CTR': 'CTR', 'AES-GCM': 'GCM', 'AES-KW': 'KW' };
const aesUsages = (name) => (name === 'AES-KW' ? ['wrapKey', 'unwrapKey'] : ['encrypt', 'decrypt', 'wrapKey', 'unwrapKey']);
const BAD_AES_USAGE = 'Unsupported key usage for an AES key';
const BAD_HMAC_USAGE = 'Unsupported key usage for an HMAC key';

function aesLength(length) {
  if (length !== 128 && length !== 192 && length !== 256) throw failure('Invalid key length', 'DataError');
  return length;
}

const aesKey = {
  generate({ name, length }, extractable, usages) {
    checkUsages(usages, aesUsages(name), BAD_AES_USAGE);
    return secretKey(randomKey(length), { name, length }, [...new Set(usages)], extractable);
  },
  import({ name }, format, data, extractable, usages) {
    checkUsages(usages, aesUsages(name), BAD_AES_USAGE);
    if (format !== 'raw' && format !== 'jwk') return undefined;
    const alg = (length) => `A${aesLength(length)}${AES_NAMES[name]}`;
    const key = format === 'raw' ? bytesOf(data) : fromJwk(data, usages, extractable, 'enc', alg);
    return secretKey(key, { name, length: aesLength(key.length * 8) }, usages, extractable);
  },
  jwk: ({ name, length }) => `A${length}${AES_NAMES[name]}`,
};

const hmacKey = {
  generate({ name, hash, length = HASHES[hash.name].block }, extractable, usages) {
    checkUsages(usages, ['sign', 'verify'], BAD_HMAC_USAGE);
    const algorithm = { name, length, hash: { name: hash.name } };
    return secretKey(randomKey(length), algorithm, [...new Set(usages)], extractable);
  },
  import({ hash, length: wanted }, format, data, extractable, usages) {
    checkUsages(usages, ['sign', 'verify'], BAD_HMAC_USAGE);
    if (format !== 'raw' && format !== 'jwk') return undefined;
    const alg = () => HASHES[hash.name].jwk;
    const key = format === 'raw' ? bytesOf(data) : fromJwk(data, usages, extractable, 'sig', alg);
    const length = key.length * 8;
    if (length === 0) throw failure('Zero-length key is not supported', 'DataError');
    if (wanted !== undefined && wanted !== length) throw failure('Invalid key length', 'DataError');
    return secretKey(key, { name: 'HMAC', hash, length }, usages, extractable);
  },
  jwk: ({ hash }) => HASHES[hash.name].jwk,
};

const derivingKey = {
  import({ name }, format, data, extractable, usages) {
    if (extractable) throw failure(`${name} keys are not extractable`, 'SyntaxError');
    checkUsages(usages, ['deriveKey', 'deriveBits'], `Unsupported key usage for a ${name} key`);
    if (format !== 'raw') return undefined;
    return secretKey(bytesOf(data), { name }, usages, false);
  },
};

const KEYS = {
  __proto__: null,
  'AES-CBC': aesKey,
  'AES-CTR': aesKey,
  'AES-GCM': aesKey,
  'AES-KW': aesKey,
  HKDF: derivingKey,
  HMAC: hmacKey,
  PBKDF2: derivingKey,
};

function requireUsages(key) {
  if (key.usages.length === 0) throw failure('Usages cannot be empty when creating a key.', 'SyntaxError');
  return key;
}

function importKey(format, data, algorithm, extractable, usages) {
  const { name } = algorithm;
  const key = KEYS[name].import(algorithm, format, data, extractable, usages);
  if (key === undefined) throw failure(`Unable to import ${name} using ${format} format`, 'NotSupportedError');
  if (key.usages.length === 0) {
    throw failure('Usages cannot be empty when importing a secret key.', 'SyntaxError');
  }
  return key;
}

function exportKey(format, key) {
  const { algorithm, extractable, usages, key: bytes } = cryptoKeySlots(key);
  const { name } = algorithm;
  const { jwk } = KEYS[name];
  if (jwk === undefined) throw failure(`${name} key export is not supported`, 'NotSupportedError');
  if (!extractable) throw failure('key is not extractable', 'InvalidAccessException');
  if (format === 'raw') return bytes.slice().buffer;
  if (format === 'jwk') return { key_ops: usages, ext: extractable, alg: jwk(algorithm), kty: 'oct', k: encodeUrl(bytes) };
  throw failure(`Unable to export ${name} secret key using ${format} format`, 'NotSupportedError');
}

const encodeUrl = (bytes) => Buffer.from(bytes).toString('base64url');
const decodeUrl = (text) => new Uint8Array(Buffer.from(text, 'base64url'));

// Operations

const TAG = 16;

/** Encrypts or decrypts, also as part of wrapping a key. */
async function cipher(encrypts, algorithm, cryptoKey, data, usage) {
  const { algorithm: own, usages, key } = cryptoKeySlots(cryptoKey);
  const { name } = algorithm;
  if (own.name !== name || !usages.includes(usage)) {
    throw failure('The requested operation is not valid for the provided key', 'InvalidAccessError');
  }
  const run = (...rest) => job((done) => aes(name, encrypts, key, data, ...rest, done));
  let bytes;
  switch (name) {
    case 'AES-CBC':
      bytes = await run(algorithm.iv, undefined, undefined);
      break;
    case 'AES-CTR':
      bytes = await run(algorithm.counter, undefined, algorithm.length);
      break;
    case 'AES-GCM': {
      const { iv, additionalData, tagLength = TAG * 8 } = algorithm;
      if (!encrypts && data.byteLength < tagLength / 8) {
        throw failure('The provided data is too small.', 'OperationError');
      }
      bytes = await run(iv, additionalData, tagLength / 8);
      break;
    }
    default:
      bytes = await run(undefined, undefined, undefined);
  }
  return bytes.buffer;
}

function signing(algorithm, key, usage) {
  const own = cryptoKeySlots(key);
  if (!own.usages.includes(usage) || algorithm.name !== own.algorithm.name) {
    throw failure(`Unable to use this key to ${usage}`, 'InvalidAccessError');
  }
  return [own.algorithm.hash.name, own.key];
}

async function deriveBits(algorithm, key, length) {
  if (length === null) throw failure('length cannot be null', 'OperationError');
  if (length % 8) throw failure('length must be a multiple of 8', 'OperationError');
  if (length === 0) return new ArrayBuffer(0);
  const { hash, salt, info, iterations } = algorithm;
  const bytes = await job((done) =>
    algorithm.name === 'HKDF'
      ? hkdf(hash.name, key, salt, info, length / 8, done)
      : pbkdf2(hash.name, key, salt, iterations, length / 8, done),
  );
  return bytes.buffer;
}

function checkDeriving(algorithm, key, usage) {
  const own = cryptoKeySlots(key);
  if (!own.usages.includes(usage)) {
    throw failure(`baseKey does not have ${usage} usage`, 'InvalidAccessError');
  }
  if (own.algorithm.name !== algorithm.name) throw failure('Key algorithm mismatch', 'InvalidAccessError');
  return own.key;
}

/** How long a derived key is, in bits. */
function derivedLength({ name, length, hash }) {
  if (name === 'HKDF' || name === 'PBKDF2') return null;
  return length ?? HASHES[hash.name].block;
}

/** Wrapping a key can use an algorithm that is only for that, or any that encrypts. */
function normalizeWrapping(algorithm, operation, otherwise) {
  try {
    return normalize(algorithm, operation);
  } catch {
    return normalize(algorithm, otherwise);
  }
}

/** Starts a method: checks what it's called on and the number of arguments, and returns a
 * function that converts one of them. */
function start(receiver, method, { length }, least) {
  if (receiver !== subtle) throw invalidThis('SubtleCrypto');
  const prefix = `Failed to execute '${method}' on 'SubtleCrypto'`;
  requireArguments(length, least, prefix);
  return (convert, value, position) => convert(value, prefix, `${position} argument`);
}

export class SubtleCrypto {
  constructor() {
    throw illegalConstructor();
  }

  async encrypt(algorithm, key, data) {
    const convert = start(this, 'encrypt', arguments, 3);
    const own = convert(convertAlgorithmIdentifier, algorithm, '1st');
    const ownKey = convert(convertKey, key, '2nd');
    const bytes = convert(convertBufferSource, data, '3rd');
    return cipher(true, normalize(own, 'encrypt'), ownKey, bytes, 'encrypt');
  }

  async decrypt(algorithm, key, data) {
    const convert = start(this, 'decrypt', arguments, 3);
    const own = convert(convertAlgorithmIdentifier, algorithm, '1st');
    const ownKey = convert(convertKey, key, '2nd');
    const bytes = convert(convertBufferSource, data, '3rd');
    return cipher(false, normalize(own, 'encrypt'), ownKey, bytes, 'decrypt');
  }

  async sign(algorithm, key, data) {
    const convert = start(this, 'sign', arguments, 3);
    const own = convert(convertAlgorithmIdentifier, algorithm, '1st');
    const ownKey = convert(convertKey, key, '2nd');
    const bytes = convert(convertBufferSource, data, '3rd');
    const [hash, secret] = signing(normalize(own, 'sign'), ownKey, 'sign');
    return (await job((done) => hmac(hash, secret, bytes, undefined, done))).buffer;
  }

  async verify(algorithm, key, signature, data) {
    const convert = start(this, 'verify', arguments, 4);
    const own = convert(convertAlgorithmIdentifier, algorithm, '1st');
    const ownKey = convert(convertKey, key, '2nd');
    const expected = convert(convertBufferSource, signature, '3rd');
    const bytes = convert(convertBufferSource, data, '4th');
    const [hash, secret] = signing(normalize(own, 'sign'), ownKey, 'verify');
    return job((done) => hmac(hash, secret, bytes, expected, done));
  }

  async digest(algorithm, data) {
    const convert = start(this, 'digest', arguments, 2);
    const own = convert(convertAlgorithmIdentifier, algorithm, '1st');
    const bytes = convert(convertBufferSource, data, '2nd');
    const { name } = normalize(own, 'digest');
    return (await job((done) => digest(name, bytes, done))).buffer;
  }

  async generateKey(algorithm, extractable, keyUsages) {
    const convert = start(this, 'generateKey', arguments, 3);
    const own = convert(convertAlgorithmIdentifier, algorithm, '1st');
    const usages = convert(convertKeyUsages, keyUsages, '3rd');
    const normalized = normalize(own, 'generateKey');
    return requireUsages(KEYS[normalized.name].generate(normalized, !!extractable, usages));
  }

  async deriveKey(algorithm, baseKey, derivedKeyAlgorithm, extractable, keyUsages) {
    const convert = start(this, 'deriveKey', arguments, 5);
    const own = convert(convertAlgorithmIdentifier, algorithm, '1st');
    const key = convert(convertKey, baseKey, '2nd');
    const derived = convert(convertAlgorithmIdentifier, derivedKeyAlgorithm, '3rd');
    const usages = convert(convertKeyUsages, keyUsages, '5th');
    const normalized = normalize(own, 'deriveBits');
    const importing = normalize(derived, 'importKey');
    const secret = checkDeriving(normalized, key, 'deriveKey');
    const length = derivedLength(normalize(derived, 'get key length'));
    const bits = await deriveBits(normalized, secret, length);
    return importKey('raw', bits, importing, !!extractable, usages);
  }

  async deriveBits(algorithm, baseKey, length = null) {
    const convert = start(this, 'deriveBits', arguments, 2);
    const own = convert(convertAlgorithmIdentifier, algorithm, '1st');
    const key = convert(convertKey, baseKey, '2nd');
    const bits = length === null ? null : convert(convertUnsignedLong, length, '3rd');
    const normalized = normalize(own, 'deriveBits');
    return deriveBits(normalized, checkDeriving(normalized, key, 'deriveBits'), bits);
  }

  async importKey(format, keyData, algorithm, extractable, keyUsages) {
    const convert = start(this, 'importKey', arguments, 4);
    const ownFormat = convert(convertKeyFormat, format, '1st');
    const data = convert(ownFormat === 'jwk' ? convertJsonWebKey : convertBufferSource, keyData, '2nd');
    const own = convert(convertAlgorithmIdentifier, algorithm, '3rd');
    const usages = convert(convertKeyUsages, keyUsages, '5th');
    return importKey(ownFormat, data, normalize(own, 'importKey'), !!extractable, usages);
  }

  async exportKey(format, key) {
    const convert = start(this, 'exportKey', arguments, 2);
    const ownFormat = convert(convertKeyFormat, format, '1st');
    return exportKey(ownFormat, convert(convertKey, key, '2nd'));
  }

  async wrapKey(format, key, wrappingKey, algorithm) {
    const convert = start(this, 'wrapKey', arguments, 4);
    const ownFormat = convert(convertKeyFormat, format, '1st');
    const wrapped = convert(convertKey, key, '2nd');
    const wrapping = convert(convertKey, wrappingKey, '3rd');
    const own = convert(convertAlgorithmIdentifier, algorithm, '4th');
    const normalized = normalizeWrapping(own, 'wrapKey', 'encrypt');
    let data = exportKey(ownFormat, wrapped);
    if (ownFormat === 'jwk') {
      let text = JSON.stringify(data);
      // AES-KW only takes whole blocks.
      if (normalized.name === 'AES-KW') text = text.padEnd(Math.ceil(text.length / 8) * 8);
      data = new TextEncoder().encode(text);
    }
    return cipher(true, normalized, wrapping, data, 'wrapKey');
  }

  async unwrapKey(format, wrappedKey, unwrappingKey, unwrapAlgo, unwrappedKeyAlgo, extractable, keyUsages) {
    const convert = start(this, 'unwrapKey', arguments, 7);
    const ownFormat = convert(convertKeyFormat, format, '1st');
    const wrapped = convert(convertBufferSource, wrappedKey, '2nd');
    const unwrapping = convert(convertKey, unwrappingKey, '3rd');
    const own = convert(convertAlgorithmIdentifier, unwrapAlgo, '4th');
    const importing = convert(convertAlgorithmIdentifier, unwrappedKeyAlgo, '5th');
    const usages = convert(convertKeyUsages, keyUsages, '7th');
    const normalized = normalizeWrapping(own, 'unwrapKey', 'encrypt');
    let data = await cipher(false, normalized, unwrapping, wrapped, 'unwrapKey');
    if (ownFormat === 'jwk') {
      try {
        data = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(data));
      } catch {
        throw failure('Invalid wrapped JWK key', 'DataError');
      }
      data = convertJsonWebKey(data, "Failed to execute 'importKey' on 'SubtleCrypto'", '2nd argument');
    }
    return importKey(ownFormat, data, normalize(importing, 'importKey'), !!extractable, usages);
  }
}
defineInterface(SubtleCrypto, [
  'encrypt',
  'decrypt',
  'sign',
  'verify',
  'digest',
  'generateKey',
  'deriveKey',
  'deriveBits',
  'importKey',
  'exportKey',
  'wrapKey',
  'unwrapKey',
]);

export const subtle = Object.create(SubtleCrypto.prototype);

provide('subtle', { SubtleCrypto, subtle });
