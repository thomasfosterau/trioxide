// Signatures, encryption with RSA and shared secrets, and the part of node:crypto that all of
// that is.

import { Buffer } from 'buffer';
import {
  KeyObject,
  createPrivateKey,
  createPublicKey,
  generateKeyPair,
  generateKeyPairSync,
  invalidCurve,
  privateKeyOf,
  publicKeyOf,
} from 'internal/crypto/asymmetric';
import { opensslError, provided, toBytes, toChunk } from 'internal/crypto/common';
import { invalidKeyType, keyObjectBytes, unsupportedDigest } from 'internal/crypto/keys';
import {
  checkFunction,
  checkObject,
  checkString,
  codedError,
  invalidArgumentType,
  invalidArgumentValue,
} from 'internal/errors';
import { provide } from 'internal/optional';
import {
  agree,
  curve_name,
  generate_key,
  key_details,
  key_from_parts,
  key_parts,
  public_key,
  rsa_cipher,
  sign as signWith,
  verify as verifyWith,
} from 'native:asymmetric';
import { digest_length } from 'native:crypto';

const Base = provided('Writable') ?? class {};

const PKCS1 = 1;
const NO_PADDING = 3;
const OAEP = 4;

const wrongKind = () =>
  opensslError('03000096', 'digital envelope routines', 'operation not supported for this keytype');
const tooLarge = () => opensslError('0200006E', 'rsa routines', 'data too large for key size');

function integerOption(options, name) {
  const value = options[name];
  if (value === undefined || value === value >> 0) return value;
  throw invalidArgumentValue(`options.${name}`, value);
}

/** What the options of a signature say besides the key: `[padding, salt, isDer]`. Without them the
 * key decides. */
function schemeOf(options) {
  const padding = integerOption(options, 'padding');
  const salt = integerOption(options, 'saltLength');
  const { dsaEncoding = 'der' } = typeof options === 'object' ? options : {};
  if (dsaEncoding !== 'der' && dsaEncoding !== 'ieee-p1363') {
    throw invalidArgumentValue('options.dsaEncoding', dsaEncoding);
  }
  return [padding ?? 0, salt, dsaEncoding === 'der'];
}

/** OpenSSL's number and library of a reason why there is no signature. */
const REASONS = {
  __proto__: null,
  'data too large for key size': ['0200006E', 'rsa routines'],
  'digest not allowed': ['1C8000AE', 'Provider routines'],
  'illegal or unsupported padding mode': ['1C8000A5', 'Provider routines'],
  'invalid digest': ['1C80007A', 'Provider routines'],
  'invalid padding mode': ['1C8000A8', 'Provider routines'],
  'invalid salt length': ['1C800070', 'Provider routines'],
  'operation not supported for this keytype': ['03000096', 'digital envelope routines'],
  'pss saltlen too small': ['1C8000AC', 'Provider routines'],
};

const reasonFor = (reason) => (reason in REASONS ? opensslError(...REASONS[reason], reason) : new Error(reason));

/** Whether signing isn't with a hash of the data, but with the data itself. */
const signsData = (type) => type === 'ed25519' || type === 'ed448';

function checkAlgorithm(isPrivate, key, algorithm) {
  if (algorithm != null && signsData(key_details(isPrivate, key)[0])) {
    return 'invalid digest';
  }
  return undefined;
}

const keyRequired = () => codedError(Error, 'ERR_CRYPTO_SIGN_KEY_REQUIRED', 'No key provided to sign');

/** Calls back with what a native function returns, or throws or returns it. A string says why there
 * is nothing. */
function finish(callback, problem, start) {
  if (callback === undefined) {
    const result = problem ?? start();
    if (typeof result === 'string') throw reasonFor(result);
    return result;
  }
  const done = (result) => {
    if (typeof result === 'string') callback(reasonFor(result));
    else callback(null, result);
  };
  if (problem === undefined) start(done);
  else setImmediate(done, problem);
  return undefined;
}

function checkOneShot(algorithm, callback) {
  if (algorithm != null) checkString(algorithm, 'algorithm');
  if (callback !== undefined) checkFunction(callback, 'callback');
}

function checkDigest(algorithm) {
  if (algorithm != null && digest_length(algorithm) === undefined) throw unsupportedDigest(algorithm);
}

function sign(algorithm, data, options, callback) {
  checkOneShot(algorithm, callback);
  const bytes = toBytes(data, 'data');
  if (!options) throw keyRequired();
  const scheme = schemeOf(options);
  const key = privateKeyOf(options);
  checkDigest(algorithm);
  const problem = checkAlgorithm(true, key, algorithm);
  return finish(callback, problem, (done) => signWith(key, algorithm, bytes, ...scheme, done));
}

export function verify(algorithm, data, options, signature, callback) {
  checkOneShot(algorithm, callback);
  const bytes = toBytes(data, 'data');
  const scheme = schemeOf(options);
  if (!ArrayBuffer.isView(signature)) {
    throw invalidArgumentType('signature', 'an instance of Buffer, TypedArray, or DataView', signature);
  }
  const key = publicKeyOf(options);
  checkDigest(algorithm);
  const problem = checkAlgorithm(false, key, algorithm);
  return finish(callback, problem, (done) => verifyWith(key, algorithm, bytes, ...scheme, signature, done));
}

/** The algorithm and the data of a Signer, which won't get more. */
let end;

/** What Sign and Verify share: the data comes in chunks. */
class Signer extends Base {
  #algorithm;
  #chunks = [];

  constructor(algorithm, options) {
    super(options);
    checkString(algorithm, 'algorithm');
    if (digest_length(algorithm) === undefined) {
      throw codedError(TypeError, 'ERR_CRYPTO_INVALID_DIGEST', 'Invalid digest');
    }
    this.#algorithm = algorithm;
  }

  #check() {
    if (this.#chunks === undefined) throw codedError(Error, 'ERR_CRYPTO_INVALID_STATE', 'Not initialised');
  }

  _write(chunk, encoding, callback) {
    this.update(chunk, encoding);
    callback();
  }

  update(data, encoding) {
    const chunk = toChunk(data, encoding);
    this.#check();
    this.#chunks.push(Buffer.from(new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength)));
    return this;
  }

  static {
    end = (signer) => {
      signer.#check();
      const data = Buffer.concat(signer.#chunks);
      signer.#chunks = undefined;
      return [signer.#algorithm, data];
    };
  }
}

function checkKind(isPrivate, key) {
  if (signsData(key_details(isPrivate, key)[0])) {
    throw codedError(Error, 'ERR_CRYPTO_UNSUPPORTED_OPERATION', 'Unsupported crypto operation');
  }
}

export class Sign extends Signer {
  sign(options, encoding) {
    if (!options) throw keyRequired();
    const key = privateKeyOf(options);
    const scheme = schemeOf(options);
    const [algorithm, data] = end(this);
    checkKind(true, key);
    const signature = signWith(key, algorithm, data, ...scheme);
    if (typeof signature === 'string') throw reasonFor(signature);
    return encoded(signature, encoding);
  }
}

export class Verify extends Signer {
  verify(options, signature, encoding) {
    const key = publicKeyOf(options);
    const scheme = schemeOf(options);
    const bytes = toBytes(signature, 'signature', encoding);
    const [algorithm, data] = end(this);
    checkKind(false, key);
    const isValid = verifyWith(key, algorithm, data, ...scheme, bytes);
    if (isValid === 'digest not allowed') return false;
    if (typeof isValid === 'string') throw reasonFor(isValid);
    return isValid;
  }
}

const encoded = (bytes, encoding) => (encoding && encoding !== 'buffer' ? bytes.toString(encoding) : bytes);

// RSA

const ENCRYPT = 0;
const DECRYPT = 1;
const SIGN = 2;
const RECOVER = 3;

/** Why RSA didn't do something. */
function cipherReason(operation, isPrivate, key, data, padding) {
  const [type, bits] = key_details(isPrivate, key);
  if (type === 'rsa-pss') {
    return operation === SIGN
      ? opensslError('1C8000A5', 'Provider routines', 'illegal or unsupported padding mode')
      : opensslError('1C8000B2', 'Provider routines', 'operation not supported for this keytype');
  }
  if (type !== 'rsa') {
    const signs = type === 'ec' || type === 'dsa' || signsData(type);
    if (signs && operation === SIGN) return new Error('error:00000000:lib(0)::reason(0)');
    return signs && operation === RECOVER
      ? opensslError('030000ED', 'digital envelope routines', 'provider signature not supported')
      : wrongKind();
  }
  if (![PKCS1, NO_PADDING, OAEP].includes(padding) || (padding === OAEP && operation > DECRYPT)) {
    return opensslError('02000076', 'rsa routines', 'unknown padding type');
  }
  const size = Math.ceil(bits / 8);
  if (operation === DECRYPT && padding === OAEP) {
    return opensslError('02000079', 'rsa routines', 'oaep decoding error');
  }
  if (data.byteLength > size || padding !== NO_PADDING) {
    return operation === RECOVER ? opensslError('0200008A', 'rsa routines', 'invalid padding') : tooLarge();
  }
  return data.byteLength < size
    ? opensslError('0200007A', 'rsa routines', 'data too small for key size')
    : opensslError('02000084', 'rsa routines', 'data too large for modulus');
}

function cipherWith(operation, defaultPadding) {
  const isPrivate = operation === DECRYPT || operation === SIGN;
  return (options, buffer) => {
    const key = (isPrivate ? privateKeyOf : publicKeyOf)(options);
    const padding = options.padding || defaultPadding;
    const { oaepHash, oaepLabel, encoding } = options;
    if (oaepHash !== undefined) checkString(oaepHash, 'key.oaepHash');
    const label = oaepLabel === undefined ? undefined : toBytes(oaepLabel, 'key.oaepLabel', encoding);
    const data = toBytes(buffer, 'buffer', encoding);
    if (oaepHash !== undefined && digest_length(oaepHash) === undefined) {
      throw codedError(Error, 'ERR_OSSL_EVP_INVALID_DIGEST', 'Invalid digest used');
    }
    const result = rsa_cipher(operation, key, data, padding, oaepHash ?? 'sha1', label);
    if (result === undefined) throw cipherReason(operation, isPrivate, key, data, padding);
    return result;
  };
}

// Shared secrets

function diffieHellman(options) {
  checkObject(options, 'options');
  const { privateKey, publicKey } = options;
  if (!(privateKey instanceof KeyObject)) throw invalidArgumentValue('options.privateKey', privateKey);
  if (!(publicKey instanceof KeyObject)) throw invalidArgumentValue('options.publicKey', publicKey);
  if (privateKey.type !== 'private') throw invalidKeyType(privateKey.type, 'private');
  if (publicKey.type === 'secret') throw invalidKeyType(publicKey.type, 'private or public');
  const types = [privateKey.asymmetricKeyType, publicKey.asymmetricKeyType];
  if (types[0] !== types[1] || !['dh', 'ec', 'x25519', 'x448'].includes(types[0])) {
    const message = `Incompatible key types for Diffie-Hellman: ${types.join(' and ')}`;
    throw codedError(Error, 'ERR_CRYPTO_INCOMPATIBLE_KEY', message);
  }
  const secret = agree(keyObjectBytes(privateKey), publicKeyOf(publicKey));
  if (typeof secret !== 'string') return secret;
  throw opensslError(secret.startsWith('mismatching') ? '1C8000CB' : '1C8000A4', 'Provider routines', secret);
}

const failed = (message) => codedError(Error, 'ERR_CRYPTO_OPERATION_FAILED', message);

/** An uncompressed point in one of its forms. */
function formed(point, format) {
  const parity = point[point.length - 1] & 1;
  switch (format || 'uncompressed') {
    case 'uncompressed':
      return point;
    case 'compressed':
      return Buffer.concat([Buffer.from([2 + parity]), point.subarray(1, (point.length + 1) / 2)]);
    case 'hybrid':
      return Buffer.concat([Buffer.from([6 + parity]), point.subarray(1)]);
    default:
      throw codedError(TypeError, 'ERR_CRYPTO_ECDH_INVALID_FORMAT', `Invalid ECDH format: ${format}`);
  }
}

function checkCurve(curve) {
  checkString(curve, 'curve');
  const name = curve_name(curve);
  if (name === undefined) throw invalidCurve();
  return name;
}

export class ECDH {
  #curve;
  #private;
  #public;

  constructor(curve) {
    this.#curve = checkCurve(curve);
  }

  static convertKey(key, curve, inputEncoding, outputEncoding, format) {
    checkString(curve, 'curve');
    const bytes = toBytes(key, 'key', inputEncoding);
    const own = key_from_parts(checkCurve(curve), false, bytes);
    if (own === undefined) throw failed('Failed to convert Buffer to EC_POINT');
    return encoded(formed(key_parts(false, own)[0], format), outputEncoding);
  }

  generateKeys(encoding, format) {
    this.#private = generate_key(this.#curve, 0, 0, undefined);
    this.#public = public_key(this.#private);
    return this.getPublicKey(encoding, format);
  }

  computeSecret(key, inputEncoding, outputEncoding) {
    const bytes = toBytes(key, 'key', inputEncoding);
    if (this.#private === undefined) {
      throw codedError(RangeError, 'ERR_CRYPTO_INVALID_KEYPAIR', 'Invalid key pair');
    }
    const other = key_from_parts(this.#curve, false, bytes);
    if (other === undefined) {
      const message = 'Public key is not valid for specified curve';
      throw codedError(Error, 'ERR_CRYPTO_ECDH_INVALID_PUBLIC_KEY', message);
    }
    return encoded(agree(this.#private, other), outputEncoding);
  }

  getPrivateKey(encoding) {
    if (this.#private === undefined) throw failed('Failed to get ECDH private key');
    const bytes = key_parts(true, this.#private)[1];
    // OpenSSL has the number without the zeros it starts with.
    return encoded(bytes.subarray(bytes.findIndex((byte) => byte !== 0)), encoding);
  }

  getPublicKey(encoding, format) {
    if (this.#public === undefined) throw failed('Failed to get ECDH public key');
    return encoded(formed(key_parts(false, this.#public)[0], format), encoding);
  }

  setPrivateKey(key, encoding) {
    const own = key_from_parts(this.#curve, true, toBytes(key, 'key', encoding));
    if (own === undefined) {
      const message = 'Private key is not valid for specified curve.';
      throw codedError(RangeError, 'ERR_CRYPTO_INVALID_KEYTYPE', message);
    }
    this.#private = own;
    this.#public = public_key(own);
    return this;
  }

  setPublicKey(key, encoding) {
    const own = key_from_parts(this.#curve, false, toBytes(key, 'key', encoding));
    if (own === undefined) throw failed('Failed to convert Buffer to EC_POINT');
    this.#public = own;
    return this;
  }
}

provide('asymmetric', {
  ECDH,
  Sign,
  Verify,
  createECDH: (curve) => new ECDH(curve),
  createPrivateKey,
  createPublicKey,
  createSign: (algorithm, options) => new Sign(algorithm, options),
  createVerify: (algorithm, options) => new Verify(algorithm, options),
  diffieHellman,
  generateKeyPair,
  generateKeyPairSync,
  privateDecrypt: cipherWith(DECRYPT, OAEP),
  privateEncrypt: cipherWith(SIGN, PKCS1),
  publicDecrypt: cipherWith(RECOVER, PKCS1),
  publicEncrypt: cipherWith(ENCRYPT, OAEP),
  sign,
  verify,
});
