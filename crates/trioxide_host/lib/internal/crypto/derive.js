// The functions that make keys of passwords and of other keys.

import { Buffer, kMaxLength } from 'buffer';
import { opensslError, toBytes } from 'internal/crypto/common';
import { invalidKeyType, keyObjectBytes, unsupportedDigest } from 'internal/crypto/keys';
import {
  checkFunction,
  checkInteger,
  checkString,
  codedError,
  invalidArgumentType,
  outOfRange,
} from 'internal/errors';
import { digest_length, hkdf as nativeHkdf, pbkdf2 as nativePbkdf2, scrypt as nativeScrypt } from 'native:crypto';

const INT32 = 2 ** 31 - 1;
const UINT32 = 2 ** 32 - 1;

const failed = () => new Error('Deriving bits failed');

/** Both forms of a function: `check` returns a function that does the work, given what to call
 * when it's done, and `finish` makes the result of its bytes. */
function forms(check, finish) {
  const sync = (...args) => {
    const bytes = check(...args)(undefined);
    if (bytes === undefined) throw failed();
    return finish(bytes);
  };
  const run = (work, callback) => {
    checkFunction(callback, 'callback');
    work((bytes) => (bytes === undefined ? callback(failed()) : callback(null, finish(bytes))));
  };
  return [sync, run];
}

function checkPbkdf2(password, salt, iterations, length, digest) {
  checkString(digest, 'digest');
  const [own, ownSalt] = [toBytes(password, 'password'), toBytes(salt, 'salt')];
  checkInteger(iterations, 'iterations', 1, INT32);
  checkInteger(length, 'keylen', 0, INT32);
  if (digest_length(digest) === undefined) throw unsupportedDigest(digest);
  return (done) => nativePbkdf2(digest, own, ownSalt, iterations, length, done);
}

const [pbkdf2Sync, runPbkdf2] = forms(checkPbkdf2, (bytes) => bytes);
export { pbkdf2Sync };

export function pbkdf2(password, salt, iterations, keylen, digest, callback) {
  if (typeof digest === 'function') [callback, digest] = [digest, undefined];
  runPbkdf2(checkPbkdf2(password, salt, iterations, keylen, digest), callback);
}

/** An option of scrypt's, which has two names. */
function cost(options, short, long, otherwise) {
  const [first, second] = [options[short], options[long]];
  if (first !== undefined) checkInteger(first, short, 0, UINT32);
  if (second !== undefined) {
    if (first !== undefined) {
      throw codedError(Error, 'ERR_CRYPTO_SCRYPT_INVALID_PARAMETER', 'Invalid scrypt parameter');
    }
    checkInteger(second, long, 0, UINT32);
  }
  return (first ?? second) || otherwise;
}

function checkScrypt(password, salt, length, options) {
  const [own, ownSalt] = [toBytes(password, 'password'), toBytes(salt, 'salt')];
  checkInteger(length, 'keylen', 0, INT32);
  const given = options || {};
  const n = cost(given, 'N', 'cost', 16384);
  const r = cost(given, 'r', 'blockSize', 8);
  const p = cost(given, 'p', 'parallelization', 1);
  if (given.maxmem !== undefined) checkInteger(given.maxmem, 'maxmem', 0);
  const most = given.maxmem || 32 << 20;
  const invalid = (reason = '') =>
    codedError(RangeError, 'ERR_CRYPTO_INVALID_SCRYPT_PARAMS', `Invalid scrypt params${reason}`);
  if (n < 2 || !Number.isInteger(Math.log2(n)) || p * r > 2 ** 30 - 1 || Math.log2(n) >= 16 * r) throw invalid();
  if (128 * r * (n + 2 + p) > most) {
    throw invalid(`: ${opensslError('030000AC', 'digital envelope routines', 'memory limit exceeded').message}`);
  }
  if (length === 0) return (done) => (done ? setImmediate(done, Buffer.alloc(0)) : Buffer.alloc(0));
  return (done) => nativeScrypt(own, ownSalt, Math.log2(n), r, p, length, done);
}

const [scryptSync, runScrypt] = forms(checkScrypt, (bytes) => bytes);
export { scryptSync };

export function scrypt(password, salt, keylen, options, callback) {
  if (callback === undefined) [callback, options] = [options, undefined];
  runScrypt(checkScrypt(password, salt, keylen, options), callback);
}

function checkSource(value, name) {
  if (typeof value === 'string' || ArrayBuffer.isView(value) || value instanceof ArrayBuffer) return toBytes(value);
  const expected = 'of type string or an instance of ArrayBuffer, TypedArray, DataView, or Buffer';
  throw invalidArgumentType(name, expected, value);
}

function checkHkdf(digest, key, salt, info, length) {
  checkString(digest, 'digest');
  const own = keyObjectBytes(key) ?? key;
  // Node aborts here.
  if (own !== key && key.type !== 'secret') throw invalidKeyType(key.type, 'secret');
  if (typeof own !== 'string' && !ArrayBuffer.isView(own) && !(own instanceof ArrayBuffer)) {
    const expected = 'of type string or an instance of SecretKeyObject, ArrayBuffer, TypedArray, DataView, or Buffer';
    throw invalidArgumentType('ikm', expected, key);
  }
  const [ownSalt, ownInfo] = [checkSource(salt, 'salt'), checkSource(info, 'info')];
  checkInteger(length, 'length', 0, kMaxLength);
  if (ownInfo.byteLength > 1024) {
    throw outOfRange('info', 'must not contain more than 1024 bytes', ownInfo.byteLength);
  }
  const size = digest_length(digest);
  if (size === undefined) throw unsupportedDigest(digest);
  if (length > 255 * Math.abs(size)) throw codedError(RangeError, 'ERR_CRYPTO_INVALID_KEYLEN', 'Invalid key length');
  return (done) => nativeHkdf(digest, toBytes(own), ownSalt, ownInfo, length, done);
}

const [hkdfSync, runHkdf] = forms(checkHkdf, (bytes) => bytes.buffer);
export { hkdfSync };

export function hkdf(digest, key, salt, info, length, callback) {
  runHkdf(checkHkdf(digest, key, salt, info, length), callback);
}
