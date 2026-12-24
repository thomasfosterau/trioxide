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
import { provide } from 'internal/optional';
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
    const [type, detail, exponent] = this.#describe();
    if (type === 'rsa') return { modulusLength: detail, publicExponent: numberOf(exponent) };
    return type === 'ec' ? { namedCurve: detail } : {};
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
  'PUBLIC KEY': ['spki', false],
  'RSA PUBLIC KEY': ['pkcs1', false],
  CERTIFICATE: ['certificate', false],
};

function labelOf(type, isPrivate) {
  if (type === 'pkcs1') return isPrivate ? 'RSA PRIVATE KEY' : 'RSA PUBLIC KEY';
  if (type === 'sec1') return 'EC PRIVATE KEY';
  return isPrivate ? 'PRIVATE KEY' : 'PUBLIC KEY';
}

function toPem(label, bytes) {
  const lines = bytes.toString('base64').match(/.{1,64}/g).join('\n');
  return `-----BEGIN ${label}-----\n${lines}\n-----END ${label}-----\n`;
}

function encode(key, { format, type, cipher, passphrase }) {
  const isPrivate = key.type === 'private';
  let bytes = export_key(type, isPrivate, keyObjectBytes(key));
  let label = labelOf(type, isPrivate);
  if (cipher != null) {
    const known = /^(?:id-)?aes-?(128|192|256)-cbc$|^aes(128|192|256)$/i.exec(cipher);
    if (known === null) throw codedError(Error, 'ERR_CRYPTO_UNKNOWN_CIPHER', 'Unknown cipher');
    if (type !== 'pkcs8') {
      const message = `Compiled programs can only encrypt keys in pkcs8, not in ${type}`;
      throw codedError(Error, 'ERR_CRYPTO_UNSUPPORTED_OPERATION', message);
    }
    bytes = encrypt_key(bytes, Number(known[1] ?? known[2]), passphrase);
    label = 'ENCRYPTED PRIVATE KEY';
  }
  return format === 'pem' ? toPem(label, bytes) : bytes;
}

const unsupported = () => opensslError('1E08010C', 'DECODER routines', 'unsupported');

function decrypt(bytes, passphrase) {
  const decrypted = decrypt_key(bytes, passphrase);
  if (decrypted === undefined) throw opensslError('1C800064', 'Provider routines', 'bad decrypt');
  return decrypted;
}

/** Reads the first key in PEM, which has to be private if `wantsPrivate`. */
function fromPem(data, passphrase, wantsPrivate) {
  const text = Buffer.from(data.buffer ?? data, data.byteOffset, data.byteLength).toString('latin1');
  for (const [, label, body] of text.matchAll(/-----BEGIN ([A-Z0-9 ]+)-----([^]*?)-----END \1-----/g)) {
    const kind = LABELS[label];
    if (kind === undefined || (wantsPrivate && !kind[1])) continue;
    if (body.includes('Proc-Type')) {
      const message = 'Compiled programs can only read encrypted keys in pkcs8';
      throw codedError(Error, 'ERR_CRYPTO_UNSUPPORTED_OPERATION', message);
    }
    let [encoding, isPrivate] = kind;
    let bytes = Buffer.from(body, 'base64');
    if (encoding === 'encrypted') {
      if (passphrase === undefined) {
        throw opensslError('07880109', 'common libcrypto routines', 'interrupted or cancelled');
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
const OKP = { __proto__: null, ed25519: 'Ed25519', x25519: 'X25519' };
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

const NOT_PROVIDED = ['rsa-pss', 'dsa', 'ed448', 'x448', 'dh'];

/** Checks the options of a new key, and returns what `generate_key` needs. */
function checkKind(type, options) {
  if (options !== undefined) checkObject(options, 'options');
  switch (type) {
    case 'rsa': {
      checkObject(options, 'options');
      const { modulusLength, publicExponent } = options;
      checkInteger(modulusLength, 'options.modulusLength', 0, UINT32);
      if (publicExponent != null) checkInteger(publicExponent, 'options.publicExponent', 0, UINT32);
      const exponent = publicExponent ?? 0x10001;
      if (exponent < 3 || exponent % 2 === 0) {
        throw new Error('error:020000B2:rsa routines::pub exponent out of range');
      }
      if (modulusLength < 1024 || modulusLength > 8192) {
        const reason = modulusLength < 512 ? 'too small' : 'not supported in compiled programs';
        throw new Error(`error:1C8000AB:Provider routines::key size ${reason}`);
      }
      return ['rsa', modulusLength, exponent];
    }
    case 'ec': {
      checkObject(options, 'options');
      const { namedCurve, paramEncoding } = options;
      checkString(namedCurve, 'options.namedCurve');
      if (paramEncoding != null && paramEncoding !== 'named') {
        throw invalidArgumentValue('options.paramEncoding', paramEncoding);
      }
      if (curve_name(namedCurve) === undefined) throw invalidCurve();
      return [namedCurve, 0, 0];
    }
    case 'ed25519':
    case 'x25519':
      return [type, 0, 0];
    default:
      if (NOT_PROVIDED.includes(type)) {
        const message = `Compiled programs can't generate keys of type ${type}`;
        throw codedError(Error, 'ERR_CRYPTO_UNSUPPORTED_OPERATION', message);
      }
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
    if (bytes === undefined) throw new Error('Key generation failed');
    return [
      shown(new PublicKeyObject(public_key(bytes)), encodings[0]),
      shown(new PrivateKeyObject(bytes), encodings[1]),
    ];
  };
}

export function generateKeyPairSync(type, options) {
  checkString(type, 'type');
  const result = checkResult(type, options);
  const [publicKey, privateKey] = result(generate_key(...checkKind(type, options)));
  return { publicKey, privateKey };
}

export function generateKeyPair(type, options, callback) {
  if (typeof options === 'function') [callback, options] = [options, undefined];
  checkFunction(callback, 'callback');
  checkString(type, 'type');
  const result = checkResult(type, options);
  generate_key(...checkKind(type, options), (bytes) => {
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
