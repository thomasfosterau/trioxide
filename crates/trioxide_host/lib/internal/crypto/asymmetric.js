// Keys with a public and a private part: KeyObjects of them, their encodings and new ones.
// `native:asymmetric` has a key as its bytes in PKCS#8 or, if it's public, SubjectPublicKeyInfo.

import { Buffer } from 'buffer';
import { opensslError, toBytes } from 'internal/crypto/common';
import { cryptoKeySlots } from 'internal/crypto/key';
import { INTERNAL, KEYS, KeyObject, VIEWS, invalidKeyType, isBytes, keyObjectBytes } from 'internal/crypto/keys';
import {
  checkFunction,
  checkInteger,
  checkObject,
  checkString,
  codedError,
  invalidArgumentType,
  invalidArgumentValue,
} from 'internal/errors';
import { provide, required } from 'internal/optional';
import { emitWarning } from 'internal/process/warning';
import { read } from 'internal/x509';
import {
  curve_name,
  decrypt_key,
  encrypt_key,
  export_key,
  generate_key,
  import_key,
  key_details,
  key_from_parts,
  key_parts,
  public_key,
} from 'native:asymmetric';
import { cipher as nativeCipher, digest_length, fill_random, hash } from 'native:crypto';

const UINT32 = 2 ** 32 - 1;

const incompatible = (type, message) =>
  codedError(Error, 'ERR_CRYPTO_INCOMPATIBLE_KEY_OPTIONS', `The selected key encoding ${type} ${message}.`);

const numberOf = (bytes) => BigInt(`0x${Buffer.from(bytes).toString('hex')}`);

class AsymmetricKeyObject extends KeyObject {
  #details;

  #describe() {
    this.#details ??= key_details(this.type === 'private', keyObjectBytes(this));
    return this.#details;
  }

  get asymmetricKeyType() {
    return this.#describe()[0];
  }

  get asymmetricKeyDetails() {
    const [type, detail, second, hashAlgorithm, mgf1HashAlgorithm, saltLength] = this.#describe();
    switch (type) {
      case 'rsa':
      case 'rsa-pss': {
        const details = { modulusLength: detail, publicExponent: numberOf(second) };
        return hashAlgorithm === undefined ? details : { ...details, hashAlgorithm, mgf1HashAlgorithm, saltLength };
      }
      case 'dsa':
        return { modulusLength: detail, divisorLength: second };
      case 'ec':
        return { namedCurve: detail };
      default:
        return {};
    }
  }
}

export class PublicKeyObject extends AsymmetricKeyObject {
  constructor(bytes) {
    super('public', bytes, INTERNAL);
  }

  export(options) {
    if (options?.format === 'jwk') return toJwk(this);
    return encode(this, checkEncoding(options, this.asymmetricKeyType, true));
  }
}

export class PrivateKeyObject extends AsymmetricKeyObject {
  constructor(bytes) {
    super('private', bytes, INTERNAL);
  }

  export(options) {
    if (options?.format === 'jwk') {
      if (options.passphrase !== undefined) throw incompatible('jwk', 'does not support encryption');
      return toJwk(this);
    }
    return encode(this, checkEncoding(options, this.asymmetricKeyType, false));
  }
}

export const keyObject = (type, bytes) =>
  type === 'private' ? new PrivateKeyObject(bytes) : new PublicKeyObject(bytes);
// For KeyObject.from.
provide('keyObject', keyObject);

// Encodings

const FORMATS = ['pem', 'der', 'jwk'];
const SINGLE = { __proto__: null, pkcs1: ['rsa', 'RSA'], sec1: ['ec', 'EC'] };

/** What the options say about how a key is encoded. Without `keyType` they are for reading. */
export function checkEncoding(options, keyType, isPublic, within) {
  checkObject(options, 'options');
  const option = (name) => `options.${within === undefined ? '' : `${within}.`}${name}`;
  const isInput = keyType === undefined;
  const { format = isInput ? 'pem' : undefined, type } = options;
  if (!FORMATS.includes(format)) throw invalidArgumentValue(option('format'), format);
  if (type !== undefined || ((!isInput || format === 'der') && format !== 'jwk')) {
    const known =
      type === 'pkcs1' ||
      (type === 'spki' && isPublic !== false) ||
      ((type === 'pkcs8' || type === 'sec1') && isPublic !== true);
    if (!known) throw invalidArgumentValue(option('type'), type);
    const single = SINGLE[type];
    if (single && !isInput && keyType !== single[0]) {
      throw incompatible(type, `can only be used for ${single[1]} keys`);
    }
  }
  if (isPublic === true) return { format, type };
  const { cipher, passphrase, encoding } = options;
  if (!isInput) {
    if (cipher != null) {
      if (typeof cipher !== 'string') throw invalidArgumentValue(option('cipher'), cipher);
      if (format === 'der' && type in SINGLE) throw incompatible(type, 'does not support encryption');
    } else if (passphrase !== undefined) throw invalidArgumentValue(option('cipher'), cipher);
  }
  if ((isInput ? passphrase !== undefined : cipher != null) && !isBytes(passphrase)) {
    throw invalidArgumentValue(option('passphrase'), passphrase);
  }
  const secret = passphrase === undefined ? undefined : toBytes(passphrase, 'key.passphrase', encoding);
  return { format, type, cipher, passphrase: secret };
}

/** The kinds of PEM: how the bytes are encoded, and whether the key is private. */
const LABELS = {
  __proto__: null,
  'PRIVATE KEY': ['pkcs8', true],
  'ENCRYPTED PRIVATE KEY': ['encrypted', true],
  'RSA PRIVATE KEY': ['pkcs1', true],
  'EC PRIVATE KEY': ['sec1', true],
  'DSA PRIVATE KEY': ['dsa', true],
  'PUBLIC KEY': ['spki', false],
  'RSA PUBLIC KEY': ['pkcs1', false],
  CERTIFICATE: ['certificate', false],
};

function labelOf(type, isPrivate) {
  if (type === 'pkcs1') return isPrivate ? 'RSA PRIVATE KEY' : 'RSA PUBLIC KEY';
  if (type === 'sec1') return 'EC PRIVATE KEY';
  return isPrivate ? 'PRIVATE KEY' : 'PUBLIC KEY';
}

function toPem(label, bytes, header = '') {
  const lines = bytes.toString('base64').match(/.{1,64}/g).join('\n');
  return `-----BEGIN ${label}-----\n${header}${lines}\n-----END ${label}-----\n`;
}

/** The key that PEM makes of a passphrase, for which it only has MD5. */
function pemKey(passphrase, iv, bits) {
  const { byteOffset, byteLength } = passphrase;
  const secret = Buffer.from(passphrase.buffer ?? passphrase, byteOffset, byteLength);
  const input = Buffer.concat([secret, iv.subarray(0, 8)]);
  let block = Buffer.alloc(0);
  let key = block;
  while (key.length < bits / 8) {
    block = hash('md5', Buffer.concat([block, input]), 16);
    key = Buffer.concat([key, block]);
  }
  return key.subarray(0, bits / 8);
}

const UPDATE = 0;
const FINAL = 1;

/** What AES makes of all of some bytes, or nothing if a key is wrong. */
function withAes(bytes, passphrase, iv, bits, encrypts) {
  const cipher = nativeCipher('cbc', pemKey(passphrase, iv, bits), iv, encrypts);
  const start = cipher(UPDATE, bytes);
  const end = cipher(FINAL);
  return typeof end === 'string' ? undefined : Buffer.concat([start, end]);
}

/** PEM that itself is encrypted, rather than the key in it. */
function encryptedPem(label, bytes, bits, passphrase) {
  const iv = Buffer.alloc(16);
  fill_random(iv);
  const about = `DEK-Info: AES-${bits}-CBC,${iv.toString('hex').toUpperCase()}`;
  const encrypted = withAes(bytes, passphrase, iv, bits, true);
  return toPem(label, encrypted, `Proc-Type: 4,ENCRYPTED\n${about}\n\n`);
}

const pemError = (number, reason) => opensslError(number, 'PEM routines', reason);

/** The bytes in encrypted PEM. */
function decryptPem(body, passphrase) {
  const [, name, digits, data] = /DEK-Info: *([^,\r\n]*),?([^\r\n]*)\r?\n([^]*)/.exec(body) ?? [];
  const known = /^AES-(128|192|256)-CBC$/.exec(name);
  if (known === null) throw pemError('04800072', 'unsupported encryption');
  if (!/^[0-9a-f]{32}$/i.test(digits)) throw pemError('04800067', 'bad iv chars');
  if (passphrase === undefined) throw interrupted();
  const bytes = withAes(Buffer.from(data, 'base64'), passphrase, Buffer.from(digits, 'hex'), Number(known[1]), false);
  if (bytes === undefined) throw badDecrypt();
  return bytes;
}

function encode(key, { format, type, cipher, passphrase }) {
  const isPrivate = key.type === 'private';
  let bytes = export_key(type, isPrivate, keyObjectBytes(key));
  let label = labelOf(type, isPrivate);
  if (cipher != null) {
    const known = /^(?:id-)?aes-?(128|192|256)-cbc$|^aes(128|192|256)$/i.exec(cipher);
    if (known === null) throw codedError(Error, 'ERR_CRYPTO_UNKNOWN_CIPHER', 'Unknown cipher');
    const bits = Number(known[1] ?? known[2]);
    if (type !== 'pkcs8') return encryptedPem(label, bytes, bits, passphrase);
    bytes = encrypt_key(bytes, bits, passphrase);
    label = 'ENCRYPTED PRIVATE KEY';
  }
  return format === 'pem' ? toPem(label, bytes) : bytes;
}

const unsupported = () => opensslError('1E08010C', 'DECODER routines', 'unsupported');

const badDecrypt = () => opensslError('1C800064', 'Provider routines', 'bad decrypt');
const interrupted = () => opensslError('07880109', 'common libcrypto routines', 'interrupted or cancelled');

function decrypt(bytes, passphrase) {
  const decrypted = decrypt_key(bytes, passphrase);
  if (decrypted === undefined) throw badDecrypt();
  return decrypted;
}

/** Reads the first key in PEM, which has to be private if `wantsPrivate`. */
function fromPem(data, passphrase, wantsPrivate) {
  const text = Buffer.from(data.buffer ?? data, data.byteOffset, data.byteLength).toString('latin1');
  for (const [, label, body] of text.matchAll(/-----BEGIN ([A-Z0-9 ]+)-----([^]*?)-----END \1-----/g)) {
    const kind = LABELS[label];
    if (kind === undefined || (wantsPrivate && !kind[1])) continue;
    let [encoding, isPrivate] = kind;
    let bytes = body.includes('ENCRYPTED') ? decryptPem(body, passphrase) : Buffer.from(body, 'base64');
    if (encoding === 'encrypted') {
      if (passphrase === undefined) {
        throw interrupted();
      }
      bytes = decrypt(bytes, passphrase);
      encoding = 'pkcs8';
    }
    if (encoding === 'certificate') {
      bytes = read(bytes)?.publicKey;
      encoding = 'spki';
    }
    const key = bytes && import_key(encoding, isPrivate, bytes);
    if (key === undefined) throw unsupported();
    return [isPrivate, key];
  }
  throw unsupported();
}

function fromDer(data, type, passphrase, wantsPrivate) {
  if (type === 'spki' || (type === 'pkcs1' && !wantsPrivate)) {
    const key = import_key(type, false, data);
    if (key !== undefined) return [false, key];
    if (type === 'spki') throw new Error('Failed to read asymmetric key');
  }
  let key = import_key(type, true, data);
  if (key === undefined && type === 'pkcs8' && isEncrypted(data)) {
    if (passphrase === undefined) {
      throw codedError(TypeError, 'ERR_MISSING_PASSPHRASE', 'Passphrase required for encrypted key');
    }
    key = import_key(type, true, decrypt(data, passphrase));
  }
  if (key !== undefined) return [true, key];
  if (!wantsPrivate) throw new Error('Failed to read asymmetric key');
  throw opensslError('0680008E', 'asn1 encoding routines', 'not enough data');
}

/** An encrypted key starts with an algorithm, and any other with a version. */
function isEncrypted(data) {
  const bytes = new Uint8Array(data.buffer ?? data, data.byteOffset, data.byteLength);
  const length = bytes[1] < 0x80 ? 0 : bytes[1] & 0x7f;
  return bytes[0] === 0x30 && bytes[2 + length] === 0x30;
}

// JSON Web Keys

const CURVES = { __proto__: null, prime256v1: 'P-256', secp384r1: 'P-384', secp521r1: 'P-521', secp256k1: 'secp256k1' };
const OKP = { __proto__: null, ed25519: 'Ed25519', x25519: 'X25519', ed448: 'Ed448', x448: 'X448' };
const RSA_PARTS = ['n', 'e', 'd', 'p', 'q', 'dp', 'dq', 'qi'];

const url = (bytes) => bytes.toString('base64url');
const fromUrl = (text) => Buffer.from(text, 'base64');

const invalidJwk = (message = 'Invalid JWK data') => codedError(TypeError, 'ERR_CRYPTO_INVALID_JWK', message);

/** An uncompressed point's two coordinates. */
function coordinates(point) {
  const size = (point.length - 1) / 2;
  return [point.subarray(1, 1 + size), point.subarray(1 + size)];
}

export function toJwk(key) {
  const [type, curve] = key_details(key.type === 'private', keyObjectBytes(key));
  const parts = key_parts(key.type === 'private', keyObjectBytes(key));
  if (type === 'rsa') {
    const jwk = { kty: 'RSA' };
    parts.forEach((part, index) => (jwk[RSA_PARTS[index]] = url(part)));
    return jwk;
  }
  if (type === 'ec') {
    const [x, y] = coordinates(parts[0]);
    const jwk = { kty: 'EC', x: url(x), y: url(y), crv: CURVES[curve] };
    if (parts.length > 1) jwk.d = url(parts[1]);
    return jwk;
  }
  if (!(type in OKP)) {
    throw codedError(Error, 'ERR_CRYPTO_JWK_UNSUPPORTED_KEY_TYPE', 'Unsupported JWK Key Type.');
  }
  const jwk = { crv: OKP[type] };
  if (parts.length > 1) jwk.d = url(parts[1]);
  return Object.assign(jwk, { x: url(parts[0]), kty: 'OKP' });
}

function pointOf(jwk) {
  const [x, y] = [fromUrl(jwk.x), fromUrl(jwk.y)];
  return Buffer.concat([Buffer.from([4]), x, y]);
}

/** The key of a JSON Web Key whose members are strings, or nothing. */
export function keyOfJwk(jwk, isPrivate) {
  switch (jwk.kty) {
    case 'RSA': {
      const parts = (isPrivate ? RSA_PARTS.slice(0, 5) : RSA_PARTS.slice(0, 2)).map((name) => fromUrl(jwk[name]));
      return key_from_parts('rsa', isPrivate, ...parts);
    }
    case 'EC': {
      const point = key_from_parts(jwk.crv, false, pointOf(jwk));
      if (!isPrivate || point === undefined) return point;
      const key = key_from_parts(jwk.crv, true, fromUrl(jwk.d));
      return key !== undefined && public_key(key).equals(point) ? key : undefined;
    }
    default:
      return key_from_parts(jwk.crv.toLowerCase(), isPrivate, fromUrl(isPrivate ? jwk.d : jwk.x));
  }
}

function checkOneOf(value, name, allowed) {
  if (allowed.includes(value)) return;
  throw invalidArgumentValue(name, value, `must be one of: ${allowed.map((one) => `'${one}'`).join(', ')}`);
}

function fromJwk(jwk, isPrivate) {
  checkObject(jwk, 'key');
  checkOneOf(jwk.kty, 'key.kty', ['RSA', 'EC', 'OKP']);
  const check = (...names) => names.forEach((name) => checkString(jwk[name], `key.${name}`));
  if (jwk.kty === 'RSA') {
    check('n', 'e');
    if (isPrivate) check('d', 'p', 'q', 'dp', 'dq', 'qi');
  } else {
    check('crv');
    const curves = {
      EC: ['P-256', 'secp256k1', 'P-384', 'P-521'],
      OKP: ['Ed25519', 'Ed448', 'X25519', 'X448'],
    };
    checkOneOf(jwk.crv, 'key.crv', curves[jwk.kty]);
    check('x');
    if (jwk.kty === 'EC') check('y');
    if (isPrivate) check('d');
  }
  const key = keyOfJwk(jwk, isPrivate);
  if (key !== undefined) return key;
  throw invalidJwk(jwk.kty === 'OKP' ? undefined : `Invalid JWK ${jwk.kty} key`);
}

// What can be a key

/** A KeyObject or a CryptoKey as a KeyObject. */
function held(value) {
  if (keyObjectBytes(value) !== undefined) return { type: value.type, bytes: keyObjectBytes(value) };
  const own = cryptoKeySlots(value);
  return own && { type: own.type, bytes: own.key };
}

/** The private key that something is, or a public one unless `wantsPrivate`. A key that is to be
 * created can't be one already, unless it's a public one of a private one. */
function prepare(value, wantsPrivate, creates) {
  const types = creates && wantsPrivate ? VIEWS : KEYS;
  const expected = `of type string or an instance of ${types}`;
  const isObject = value !== null && typeof value === 'object' && !isBytes(value);
  const isWrapped = isObject && held(value) === undefined;
  const key = isWrapped ? value.key : value;
  const own = held(key);
  if (own !== undefined) {
    if (creates && wantsPrivate) throw invalidArgumentType('key', expected, key);
    if (own.type === 'private') return own;
    if (wantsPrivate || creates) throw invalidKeyType(own.type, 'private');
    if (own.type !== 'public') throw invalidKeyType(own.type, 'private or public');
    return own;
  }
  if (!isObject && !isBytes(value)) throw invalidArgumentType('key', expected, value);
  if (isWrapped && value.format === 'jwk') {
    checkObject(key, 'key.key');
    return { type: wantsPrivate ? 'private' : 'public', bytes: fromJwk(key, wantsPrivate) };
  }
  if (!isBytes(key)) throw invalidArgumentType('key.key', expected, key);
  const data = toBytes(key, 'key', isWrapped ? value.encoding : undefined);
  const options = isWrapped ? checkEncoding(value, undefined, wantsPrivate ? false : undefined) : { format: 'pem' };
  const [isPrivate, bytes] =
    options.format === 'pem'
      ? fromPem(data, options.passphrase, wantsPrivate)
      : fromDer(data, options.type, options.passphrase, wantsPrivate);
  return { type: isPrivate ? 'private' : 'public', bytes };
}

export { KeyObject };

/** The bytes of the private key that an argument has. */
export const privateKeyOf = (value) => prepare(value, true, false).bytes;

/** The bytes of the public key that an argument has, or has a private key of. */
export function publicKeyOf(value) {
  const { type, bytes } = prepare(value, false, false);
  return type === 'private' ? public_key(bytes) : bytes;
}

export const createPrivateKey = (key) => new PrivateKeyObject(prepare(key, true, true).bytes);

export function createPublicKey(key) {
  const { type, bytes } = prepare(key, false, true);
  return new PublicKeyObject(type === 'private' ? public_key(bytes) : bytes);
}

// New keys

export const invalidCurve = () => codedError(TypeError, 'ERR_CRYPTO_INVALID_CURVE', 'Invalid EC curve name');

function deprecated(old, name) {
  emitWarning(`"options.${old}" is deprecated, use "options.${name}" instead.`, 'DeprecationWarning', 'DEP0154');
}

/** What the options say about the signatures of a new key for PSS: `[hash, mask, salt]`. */
function pssLimits({ hash, mgf1Hash, hashAlgorithm, mgf1HashAlgorithm, saltLength }) {
  if (saltLength !== undefined) checkInteger(saltLength, 'options.saltLength', 0, 2 ** 31 - 1);
  if (hashAlgorithm !== undefined) checkString(hashAlgorithm, 'options.hashAlgorithm');
  if (mgf1HashAlgorithm !== undefined) checkString(mgf1HashAlgorithm, 'options.mgf1HashAlgorithm');
  if (hash !== undefined) {
    deprecated('hash', 'hashAlgorithm');
    checkString(hash, 'options.hash');
    if (hashAlgorithm && hash !== hashAlgorithm) throw invalidArgumentValue('options.hash', hash);
  }
  if (mgf1Hash !== undefined) {
    deprecated('mgf1Hash', 'mgf1HashAlgorithm');
    checkString(mgf1Hash, 'options.mgf1Hash');
    if (mgf1HashAlgorithm && mgf1Hash !== mgf1HashAlgorithm) throw invalidArgumentValue('options.mgf1Hash', mgf1Hash);
  }
  const [own, mask] = [hashAlgorithm || hash, mgf1HashAlgorithm || mgf1Hash];
  for (const [name, kind] of [
    [own, 'digest'],
    [mask, 'MGF1 digest'],
  ]) {
    if (name !== undefined && digest_length(name) === undefined) {
      throw codedError(TypeError, 'ERR_CRYPTO_INVALID_DIGEST', `Invalid ${kind}: ${name}`);
    }
  }
  if (own === undefined && mask === undefined && saltLength === undefined) return undefined;
  const digest = own ?? 'sha1';
  const salt = saltLength ?? Math.abs(digest_length(digest));
  if (salt > 255) {
    const message = `Compiled programs can only make keys whose salts have up to 255 bytes, not ${salt}`;
    throw codedError(Error, 'ERR_CRYPTO_UNSUPPORTED_OPERATION', message);
  }
  return [digest, mask ?? digest, salt];
}

/** Checks the options of a new key, and returns the function that makes it. That returns the key's
 * bytes or calls back with them, or with a string that says why there is none. */
function checkKind(type, options) {
  if (options !== undefined) checkObject(options, 'options');
  const generate = (...kind) => (done) => generate_key(...kind, done);
  switch (type) {
    case 'rsa':
    case 'rsa-pss': {
      checkObject(options, 'options');
      const { modulusLength, publicExponent } = options;
      checkInteger(modulusLength, 'options.modulusLength', 0, UINT32);
      if (publicExponent != null) checkInteger(publicExponent, 'options.publicExponent', 0, UINT32);
      const limits = type === 'rsa' ? undefined : pssLimits(options);
      const exponent = publicExponent ?? 0x10001;
      if (exponent < 3 || exponent % 2 === 0) {
        throw new Error('error:020000B2:rsa routines::pub exponent out of range');
      }
      if (modulusLength < 1024 || modulusLength > 8192) {
        const reason = modulusLength < 512 ? 'too small' : 'not supported in compiled programs';
        throw new Error(`error:1C8000AB:Provider routines::key size ${reason}`);
      }
      return generate(type, modulusLength, exponent, limits);
    }
    case 'dsa': {
      checkObject(options, 'options');
      const { modulusLength, divisorLength } = options;
      checkInteger(modulusLength, 'options.modulusLength', 0, UINT32);
      if (divisorLength != null) checkInteger(divisorLength, 'options.divisorLength', 0, 2 ** 31 - 1);
      return generate(type, modulusLength, divisorLength ?? 224, undefined);
    }
    case 'ec': {
      checkObject(options, 'options');
      const { namedCurve, paramEncoding } = options;
      checkString(namedCurve, 'options.namedCurve');
      if (paramEncoding != null && paramEncoding !== 'named') {
        throw invalidArgumentValue('options.paramEncoding', paramEncoding);
      }
      if (curve_name(namedCurve) === undefined) throw invalidCurve();
      return generate(namedCurve, 0, 0, undefined);
    }
    case 'ed25519':
    case 'x25519':
    case 'ed448':
    case 'x448':
      return generate(type, 0, 0, undefined);
    case 'dh':
      checkObject(options, 'options');
      return required('newExchangeKey', "keys of type 'dh'")(options, key_from_parts);
    default:
      throw invalidArgumentValue('type', type, 'must be a supported key type');
  }
}

/** Checks how a new pair is to be returned, and returns the function that does that. */
function checkResult(type, options) {
  const encodings = [
    ['publicKeyEncoding', true],
    ['privateKeyEncoding', false],
  ].map(([name, isPublic]) => {
    const encoding = options?.[name];
    if (encoding == null) return undefined;
    if (typeof encoding !== 'object') throw invalidArgumentValue(`options.${name}`, encoding);
    return checkEncoding(encoding, type, isPublic, name);
  });
  const shown = (key, encoding) => {
    if (encoding === undefined) return key;
    return encoding.format === 'jwk' ? toJwk(key) : encode(key, encoding);
  };
  return (bytes) => {
    if (typeof bytes === 'string') throw new Error(bytes);
    return [
      shown(new PublicKeyObject(public_key(bytes)), encodings[0]),
      shown(new PrivateKeyObject(bytes), encodings[1]),
    ];
  };
}

export function generateKeyPairSync(type, options) {
  checkString(type, 'type');
  const result = checkResult(type, options);
  const [publicKey, privateKey] = result(checkKind(type, options)());
  return { publicKey, privateKey };
}

export function generateKeyPair(type, options, callback) {
  if (typeof options === 'function') [callback, options] = [options, undefined];
  checkFunction(callback, 'callback');
  checkString(type, 'type');
  const result = checkResult(type, options);
  checkKind(type, options)((bytes) => {
    let keys;
    try {
      keys = result(bytes);
    } catch (error) {
      callback(error);
      return;
    }
    callback(null, ...keys);
  });
}

Object.defineProperty(generateKeyPair, Symbol.for('nodejs.util.promisify.custom'), {
  configurable: true,
  value: (type, options) =>
    new Promise((resolve, reject) => {
      generateKeyPair(type, options, (error, publicKey, privateKey) => {
        if (error) reject(error);
        else resolve({ publicKey, privateKey });
      });
    }),
});
