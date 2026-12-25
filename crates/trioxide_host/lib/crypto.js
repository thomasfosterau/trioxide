// node:crypto. What has to do with asymmetric keys is in `internal/crypto/signatures`, for the
// programs that name it.

import { Buffer, kMaxLength } from 'buffer';
import { isBuffer } from 'internal/crypto/common';
import { Cipheriv, Decipheriv, createCipheriv, createDecipheriv, getCipherInfo, getCiphers } from 'internal/crypto/cipher';
import { hkdf, hkdfSync, pbkdf2, pbkdf2Sync, scrypt, scryptSync } from 'internal/crypto/derive';
import { Hash, Hmac, createHash, createHmac, hash } from 'internal/crypto/hash';
import { KeyObject, createSecretKey, generateKey, generateKeySync } from 'internal/crypto/keys';
import { getRandomValues, randomUUID } from 'internal/crypto/random';
import { crypto as webcrypto } from 'internal/crypto/web';
import { provided, required } from 'internal/optional';
import { checkFunction, checkString, codedError, invalidArgumentType, outOfRange } from 'internal/errors';
import { equal, fill_random } from 'native:crypto';

const { subtle } = webcrypto;

const MOST = Math.min(kMaxLength, 2 ** 31 - 1);

function checkNumber(value, name) {
  if (typeof value !== 'number') throw invalidArgumentType(name, 'of type number', value);
}

function checkOffset(offset, elementSize, length) {
  checkNumber(offset, 'offset');
  const own = offset * elementSize;
  const most = Math.min(length, MOST);
  if (!(own >= 0 && own <= most)) throw outOfRange('offset', `>= 0 && <= ${most}`, own);
  return own >>> 0;
}

function checkSize(size, elementSize, offset, length) {
  checkNumber(size, 'size');
  const own = size * elementSize;
  if (!(own >= 0 && own <= MOST)) throw outOfRange('size', `>= 0 && <= ${MOST}`, own);
  if (own + offset > length) throw outOfRange('size + offset', `<= ${length}`, own + offset);
  return own >>> 0;
}

function randomBytes(size, callback) {
  const length = checkSize(size, 1, 0, Infinity);
  if (callback !== undefined) checkFunction(callback, 'callback');
  const bytes = Buffer.from(new ArrayBuffer(length));
  fill_random(bytes);
  if (callback === undefined) return bytes;
  setImmediate(callback, null, bytes);
}

function checkFilled(view) {
  if (!ArrayBuffer.isView(view) && !isBuffer(view)) {
    throw invalidArgumentType('buf', 'an instance of ArrayBuffer or ArrayBufferView', view);
  }
}

function randomFillSync(view, offset = 0, size = undefined) {
  checkFilled(view);
  const elementSize = view.BYTES_PER_ELEMENT || 1;
  const start = checkOffset(offset, elementSize, view.byteLength);
  const length =
    size === undefined ? view.byteLength - start : checkSize(size, elementSize, start, view.byteLength);
  fill_random(view, start, length);
  return view;
}

function randomFill(view, offset, size, callback) {
  checkFilled(view);
  if (typeof offset === 'function') [callback, offset, size] = [offset, 0, undefined];
  else if (typeof size === 'function') [callback, size] = [size, undefined];
  else checkFunction(callback, 'callback');
  randomFillSync(view, offset, size);
  setImmediate(callback, null, view);
}

const INTS = 2 ** 48 - 1;
const cache = Buffer.from(new ArrayBuffer(6 * 1024));
let next = cache.length;

function randomInt(min, max, callback) {
  const isOnlyMax = max === undefined || typeof max === 'function';
  if (isOnlyMax) [callback, max, min] = [max, min, 0];
  if (callback !== undefined) checkFunction(callback, 'callback');
  if (!Number.isSafeInteger(min)) throw invalidArgumentType('min', 'a safe integer', min);
  if (!Number.isSafeInteger(max)) throw invalidArgumentType('max', 'a safe integer', max);
  if (max <= min) throw outOfRange('max', `greater than the value of "min" (${min})`, max);
  const range = max - min;
  if (range > INTS) throw outOfRange(`max${isOnlyMax ? '' : ' - min'}`, `<= ${INTS}`, range);
  // Above this, some numbers would come up more often than others.
  const limit = INTS - (INTS % range);
  let value;
  do {
    if (next === cache.length) {
      fill_random(cache);
      next = 0;
    }
    value = cache.readUIntBE(next, 6);
    next += 6;
  } while (value >= limit);
  value = (value % range) + min;
  if (callback === undefined) return value;
  process.nextTick(callback, undefined, value);
}

function timingSafeEqual(first, second) {
  for (const [value, name] of [
    [first, 'buf1'],
    [second, 'buf2'],
  ]) {
    if (!ArrayBuffer.isView(value) && !isBuffer(value)) {
      const message = `The "${name}" argument must be an instance of ArrayBuffer, Buffer, TypedArray, or DataView.`;
      throw codedError(TypeError, 'ERR_INVALID_ARG_TYPE', message);
    }
  }
  if (first.byteLength !== second.byteLength) {
    const message = 'Input buffers must have the same byte length';
    throw codedError(RangeError, 'ERR_CRYPTO_TIMING_SAFE_EQUAL_LENGTH', message);
  }
  return equal(first, second);
}

const getHashes = () => [
  'RSA-MD5',
  'RSA-RIPEMD160',
  'RSA-SHA1',
  'RSA-SHA224',
  'RSA-SHA256',
  'RSA-SHA3-224',
  'RSA-SHA3-256',
  'RSA-SHA3-384',
  'RSA-SHA3-512',
  'RSA-SHA384',
  'RSA-SHA512',
  'RSA-SHA512/224',
  'RSA-SHA512/256',
  'blake2b512',
  'blake2s256',
  'md5',
  'ripemd',
  'ripemd160',
  'rmd160',
  'sha1',
  'sha224',
  'sha256',
  'sha3-224',
  'sha3-256',
  'sha3-384',
  'sha3-512',
  'sha384',
  'sha512',
  'sha512-224',
  'sha512-256',
  'shake128',
  'shake256',
];

const getCurves = () => ['prime256v1', 'secp256k1', 'secp384r1', 'secp521r1'];

const constants = {
  __proto__: null,
  RSA_PKCS1_PADDING: 1,
  RSA_NO_PADDING: 3,
  RSA_PKCS1_OAEP_PADDING: 4,
  RSA_X931_PADDING: 5,
  RSA_PKCS1_PSS_PADDING: 6,
  RSA_PSS_SALTLEN_DIGEST: -1,
  RSA_PSS_SALTLEN_MAX_SIGN: -2,
  RSA_PSS_SALTLEN_AUTO: -2,
  POINT_CONVERSION_COMPRESSED: 2,
  POINT_CONVERSION_UNCOMPRESSED: 4,
  POINT_CONVERSION_HYBRID: 6,
};

/** What an optional part can do, or functions that say why they can't. */
const part = (name) =>
  provided(name) ?? new Proxy({}, { get: (_, api) => () => required(name, `${api} of node:crypto`) });
const {
  ECDH,
  Sign,
  Verify,
  createECDH,
  createPrivateKey,
  createPublicKey,
  createSign,
  createVerify,
  diffieHellman,
  generateKeyPair,
  generateKeyPairSync,
  privateDecrypt,
  privateEncrypt,
  publicDecrypt,
  publicEncrypt,
  sign,
  verify,
} = part('asymmetric');
const { checkPrime, checkPrimeSync, generatePrime, generatePrimeSync } = part('primes');
const { DiffieHellman, DiffieHellmanGroup, createDiffieHellman, createDiffieHellmanGroup } = part('diffieHellman');

/** The class of certificates, or one that says why there is none. */
const X509Certificate =
  provided('X509Certificate') ??
  class X509Certificate {
    constructor() {
      required('X509Certificate', 'X509Certificate of node:crypto');
    }
  };

const getFips = () => 0;

/** The algorithms aren't a validated module. */
function setFips(value) {
  if (value) {
    throw codedError(Error, 'ERR_CRYPTO_FIPS_UNAVAILABLE', 'Cannot set FIPS mode in a non-FIPS build.');
  }
}

/** Engines are libraries for OpenSSL. */
function setEngine(id) {
  checkString(id, 'id');
  throw codedError(Error, 'ERR_CRYPTO_ENGINE_UNKNOWN', `Engine "${id}" was not found`);
}

const secureHeapUsed = () => ({ total: 0, used: 0, utilization: 0, min: 0 });

export {
  Cipheriv,
  Decipheriv,
  DiffieHellman,
  DiffieHellmanGroup,
  ECDH,
  Hash,
  Hmac,
  KeyObject,
  Sign,
  Verify,
  X509Certificate,
  checkPrime,
  checkPrimeSync,
  constants,
  createCipheriv,
  createDecipheriv,
  createDiffieHellman,
  createDiffieHellmanGroup,
  createECDH,
  createHash,
  createHmac,
  createPrivateKey,
  createPublicKey,
  createSecretKey,
  createSign,
  createVerify,
  diffieHellman,
  generateKey,
  generateKeyPair,
  generateKeyPairSync,
  generateKeySync,
  generatePrime,
  generatePrimeSync,
  getCipherInfo,
  getCiphers,
  getCurves,
  createDiffieHellmanGroup as getDiffieHellman,
  getFips,
  getHashes,
  getRandomValues,
  hash,
  hkdf,
  hkdfSync,
  pbkdf2,
  pbkdf2Sync,
  privateDecrypt,
  privateEncrypt,
  publicDecrypt,
  publicEncrypt,
  randomBytes,
  randomFill,
  randomFillSync,
  randomInt,
  randomUUID,
  scrypt,
  scryptSync,
  secureHeapUsed,
  setEngine,
  setFips,
  sign,
  subtle,
  timingSafeEqual,
  verify,
  webcrypto,
};

export default {
  Cipheriv,
  Decipheriv,
  DiffieHellman,
  DiffieHellmanGroup,
  ECDH,
  Hash,
  Hmac,
  KeyObject,
  Sign,
  Verify,
  X509Certificate,
  checkPrime,
  checkPrimeSync,
  constants,
  createCipheriv,
  createDecipheriv,
  createDiffieHellman,
  createDiffieHellmanGroup,
  createECDH,
  createHash,
  createHmac,
  createPrivateKey,
  createPublicKey,
  createSecretKey,
  createSign,
  createVerify,
  diffieHellman,
  generateKey,
  generateKeyPair,
  generateKeyPairSync,
  generateKeySync,
  generatePrime,
  generatePrimeSync,
  getCipherInfo,
  getCiphers,
  getCurves,
  getDiffieHellman: createDiffieHellmanGroup,
  getFips,
  getHashes,
  getRandomValues,
  hash,
  hkdf,
  hkdfSync,
  pbkdf2,
  pbkdf2Sync,
  privateDecrypt,
  privateEncrypt,
  publicDecrypt,
  publicEncrypt,
  randomBytes,
  randomFill,
  randomFillSync,
  randomInt,
  randomUUID,
  scrypt,
  scryptSync,
  secureHeapUsed,
  setEngine,
  setFips,
  sign,
  subtle,
  timingSafeEqual,
  verify,
  webcrypto,
};
