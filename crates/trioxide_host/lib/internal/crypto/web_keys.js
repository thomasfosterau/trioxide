// The algorithms of `crypto.subtle` that have a public and a private key.

import { keyObject, keyOfJwk, toJwk } from 'internal/crypto/asymmetric';
import { createCryptoKey, cryptoKeySlots } from 'internal/crypto/key';
import { FAILED, checkJwk, checkUsages, failure, job } from 'internal/crypto/subtle_common';
import {
  BYTES,
  HASH,
  NAME,
  convertBufferSource,
  convertKey,
  convertLong,
  convertString,
  defineParameters,
  support,
} from 'internal/crypto/webidl';
import { provide } from 'internal/optional';
import {
  agree,
  curve_name,
  generate_key,
  import_key,
  key_details,
  key_from_parts,
  key_parts,
  public_key,
  rsa_cipher,
  sign,
  verify,
} from 'native:asymmetric';

const PKCS1 = 1;
const OAEP = 4;
const PSS = 6;

const OPERATIONS = {
  __proto__: null,
  'RSASSA-PKCS1-v1_5': { public: ['verify'], private: ['sign'], article: 'a RSA' },
  'RSA-PSS': { public: ['verify'], private: ['sign'], article: 'a RSA' },
  'RSA-OAEP': { public: ['encrypt', 'wrapKey'], private: ['decrypt', 'unwrapKey'], article: 'a RSA' },
  ECDSA: { public: ['verify'], private: ['sign'], article: 'an ECDSA' },
  ECDH: { public: [], private: ['deriveKey', 'deriveBits'], article: 'an ECDH' },
  Ed25519: { public: ['verify'], private: ['sign'], article: 'an Ed25519' },
  X25519: { public: [], private: ['deriveKey', 'deriveBits'], article: 'an X25519' },
  Ed448: { public: ['verify'], private: ['sign'], article: 'an Ed448' },
  X448: { public: [], private: ['deriveKey', 'deriveBits'], article: 'an X448' },
};

/** How many bytes the public keys of the curves that have only one coordinate have. */
const SIZES = { __proto__: null, Ed25519: 32, X25519: 32, Ed448: 57, X448: 56 };
const signsData = (name) => name === 'Ed25519' || name === 'Ed448';

const isRsa = (name) => name.startsWith('RSA');
const isCurve = (name) => name.startsWith('EC');
const forEncryption = (name) => ['RSA-OAEP', 'ECDH', 'X25519', 'X448'].includes(name);

/** What an algorithm is called in a JSON Web Key, given its hash. */
function jwkName({ name, hash }) {
  if (signsData(name)) return name;
  const bits = hash?.name.slice(4);
  switch (name) {
    case 'RSASSA-PKCS1-v1_5':
      return `RS${bits}`;
    case 'RSA-PSS':
      return `PS${bits}`;
    case 'RSA-OAEP':
      return bits === '1' ? 'RSA-OAEP' : `RSA-OAEP-${bits}`;
    default:
      return undefined;
  }
}

/** The number that a big integer is, if it's less than 2 ** 32. */
function smallNumber(bytes) {
  let number = 0;
  for (const byte of bytes) number = number * 256 + byte;
  return number < 2 ** 32 ? number : undefined;
}

const cryptoKey = (type, key, algorithm, usages, extractable) =>
  createCryptoKey({ type, extractable, algorithm, usages, key });

async function generate(algorithm, extractable, usages) {
  const { name, namedCurve, modulusLength, publicExponent, hash } = algorithm;
  const operations = OPERATIONS[name];
  let own = { name };
  let kind = [name.toLowerCase(), 0, 0];
  if (isRsa(name)) {
    const exponent = smallNumber(publicExponent);
    if (exponent === undefined) {
      throw failure('The publicExponent must be equivalent to an unsigned 32-bit value', 'OperationError');
    }
    own = { name, modulusLength, publicExponent, hash: { name: hash.name } };
    kind = ['rsa', modulusLength, exponent];
  } else if (isCurve(name)) {
    own = { name, namedCurve };
    kind = [namedCurve, 0, 0];
  }
  const all = [...operations.public, ...operations.private];
  checkUsages(usages, all, `Unsupported key usage for ${operations.article} key`);
  if (kind[0] === 'rsa' && (kind[2] < 3 || kind[2] % 2 === 0)) throw failure(FAILED, 'OperationError');
  const key = await job((done) => generate_key(...kind, undefined, done));
  const allowed = (type) => operations[type].filter((usage) => usages.includes(usage));
  const publicKey = cryptoKey('public', public_key(key), own, allowed('public'), true);
  const privateKey = cryptoKey('private', key, own, allowed('private'), extractable);
  return name in SIZES
    ? { __proto__: null, privateKey, publicKey }
    : { __proto__: null, publicKey, privateKey };
}

const invalidData = () => failure('Invalid keyData', 'DataError');

function fromJwk(jwk, algorithm, extractable, usages, check) {
  const { name, namedCurve } = algorithm;
  const isPrivate = jwk.d !== undefined;
  const mismatch = () => failure('JWK "alg" does not match the requested algorithm', 'DataError');
  if (!jwk.kty) throw invalidData();
  const kty = isRsa(name) ? 'RSA' : isCurve(name) ? 'EC' : 'OKP';
  if (jwk.kty !== kty) throw failure('Invalid JWK "kty" Parameter', 'DataError');
  if (kty === 'EC' && jwk.crv !== namedCurve) {
    throw failure('JWK "crv" does not match the requested algorithm', 'DataError');
  }
  if (kty === 'OKP' && jwk.crv !== name) {
    throw failure('JWK "crv" Parameter and algorithm name mismatch', 'DataError');
  }
  if (kty !== 'OKP') check(isPrivate);
  checkJwk(jwk, usages, extractable, forEncryption(name) ? 'enc' : 'sig');
  if (jwk.alg !== undefined) {
    if (kty === 'RSA' && jwk.alg !== jwkName(algorithm)) throw mismatch();
    if (signsData(name) && jwk.alg !== name && jwk.alg !== 'EdDSA') throw mismatch();
    const curves = { __proto__: null, ES256: 'P-256', ES384: 'P-384', ES512: 'P-521' };
    if (name === 'ECDSA' && curves[jwk.alg] !== namedCurve) throw mismatch();
  }
  if (kty === 'OKP') {
    if (isPrivate && typeof jwk.x !== 'string') throw failure('Invalid JWK', 'DataError');
    check(isPrivate);
  }
  const names = { RSA: ['n', 'e'], EC: ['x', 'y'], OKP: ['x'] }[kty];
  if (kty === 'RSA' && isPrivate) names.push('p', 'q', 'dp', 'dq', 'qi');
  if (names.some((member) => jwk[member] === undefined)) throw invalidData();
  const key = keyOfJwk(jwk, isPrivate);
  if (key === undefined) throw invalidData();
  if (kty === 'OKP' && isPrivate) {
    const other = keyOfJwk(jwk, false);
    if (other === undefined || !public_key(key).equals(other)) throw invalidData();
  }
  return [isPrivate, key];
}

function importKey(algorithm, format, data, extractable, usages) {
  const { name, namedCurve } = algorithm;
  const check = (isPrivate) => {
    const allowed = OPERATIONS[name][isPrivate ? 'private' : 'public'];
    checkUsages(usages, allowed, `Unsupported key usage for ${isRsa(name) ? 'an' : 'a'} ${name} key`);
  };
  let isPrivate = false;
  let key;
  switch (format) {
    case 'spki':
    case 'pkcs8':
      isPrivate = format === 'pkcs8';
      check(isPrivate);
      key = import_key(format, isPrivate, data);
      break;
    case 'jwk':
      [isPrivate, key] = fromJwk(data, algorithm, extractable, usages, check);
      break;
    default:
      if (isRsa(name)) return undefined;
      check(false);
      if (!isCurve(name) && data.byteLength !== SIZES[name]) {
        throw failure(`${name} raw keys must be exactly ${SIZES[name]}-bytes`, 'DataError');
      }
      key = key_from_parts(isCurve(name) ? namedCurve : name.toLowerCase(), false, data);
  }
  if (key === undefined) throw invalidData();
  const [type, detail, exponent] = key_details(isPrivate, key);
  const expected = isRsa(name) ? 'rsa' : isCurve(name) ? 'ec' : name.toLowerCase();
  if (type !== expected) throw failure('Invalid key type', 'DataError');
  let own = { name };
  if (type === 'rsa') {
    own = { name, modulusLength: detail, publicExponent: new Uint8Array(exponent), hash: algorithm.hash };
  } else if (type === 'ec') {
    if (detail !== curve_name(namedCurve)) throw failure('Named curve mismatch', 'DataError');
    own = { name, namedCurve };
  }
  return cryptoKey(isPrivate ? 'private' : 'public', key, own, usages, extractable);
}

/** The key in a format, or nothing if it can't have that one. */
function exportKey({ type, algorithm, extractable, usages, key }, format) {
  switch (format) {
    case 'jwk': {
      const alg = jwkName(algorithm);
      const about = { key_ops: usages, ext: extractable };
      if (alg !== undefined) about.alg = alg;
      return Object.assign(about, toJwk(keyObject(type, key)));
    }
    case 'raw':
      if (type !== 'public' || isRsa(algorithm.name)) return undefined;
      return new Uint8Array(key_parts(false, key)[0]).buffer;
    default:
      return (format === 'spki') === (type === 'public') ? new Uint8Array(key).buffer : undefined;
  }
}

function checkType(type, wanted) {
  if (type !== wanted) throw failure(`Key must be a ${wanted} key`, 'InvalidAccessError');
}

/** What the native functions need to know about a signature. */
function schemeOf({ algorithm: own }, { hash, saltLength }) {
  const name = (hash ?? own.hash)?.name;
  if (own.name === 'RSA-PSS') {
    const most = Math.ceil((own.modulusLength - 1) / 8) - HASH_SIZES[name] - 2;
    if (saltLength > most) throw failure(FAILED, 'OperationError');
    return [name, PSS, saltLength];
  }
  return [name, PKCS1, 0];
}

const HASH_SIZES = { __proto__: null, 'SHA-1': 20, 'SHA-256': 32, 'SHA-384': 48, 'SHA-512': 64 };

function signWith(own, algorithm, data) {
  checkType(own.type, 'private');
  const [hash, padding, salt] = schemeOf(own, algorithm);
  return job((done) => sign(own.key, hash, data, padding, salt, false, done));
}

function verifyWith(own, algorithm, data, signature) {
  checkType(own.type, 'public');
  const [hash, padding, salt] = schemeOf(own, algorithm);
  return job((done) => verify(own.key, hash, data, padding, salt, false, signature, done));
}

function cipher(encrypts, own, { label }, data) {
  if (own.type !== (encrypts ? 'public' : 'private')) {
    throw failure('The requested operation is not valid for the provided key', 'InvalidAccessError');
  }
  const { hash } = own.algorithm;
  return job((done) => rsa_cipher(encrypts ? 0 : 1, own.key, data, OAEP, hash.name, label, done));
}

async function derive({ public: other }, base, length) {
  const [own, theirs] = [cryptoKeySlots(base), cryptoKeySlots(other)];
  if (own.type !== 'private') throw failure('baseKey must be a private key', 'InvalidAccessError');
  if (own.algorithm.name !== theirs.algorithm.name) {
    throw failure('The public and private keys must be of the same type', 'InvalidAccessError');
  }
  if (own.algorithm.namedCurve !== theirs.algorithm.namedCurve) {
    throw failure('Named curve mismatch', 'InvalidAccessError');
  }
  const bits = new Uint8Array(await job((done) => agree(own.key, theirs.key, done)));
  if (length === null) return bits.buffer;
  const size = Math.ceil(length / 8);
  if (bits.length < size) throw failure('derived bit length is too small', 'OperationError');
  const some = bits.slice(0, size);
  if (length % 8) some[size - 1] &= 0xff << (8 - (length % 8));
  return some.buffer;
}

const NAMED_CURVE = [
  convertString,
  true,
  (curve) => {
    if (!['P-256', 'P-384', 'P-521'].includes(curve)) {
      throw failure('Unrecognized namedCurve', 'NotSupportedError');
    }
  },
];

defineParameters({
  Ed448Params: {
    context: [
      convertBufferSource,
      false,
      ({ byteLength }) => {
        if (byteLength > 0) throw failure('Non zero-length context is not supported.', 'NotSupportedError');
      },
    ],
    name: NAME,
  },
  RsaHashedKeyGenParams: { hash: HASH, modulusLength: [convertLong, true], name: NAME, publicExponent: BYTES },
  RsaHashedImportParams: { hash: HASH, name: NAME },
  RsaPssParams: { name: NAME, saltLength: [convertLong, true] },
  RsaOaepParams: { label: [convertBufferSource], name: NAME },
  EcdsaParams: { hash: HASH, name: NAME },
  EcKeyGenParams: { name: NAME, namedCurve: NAMED_CURVE },
  EcKeyImportParams: { name: NAME, namedCurve: NAMED_CURVE },
  EcdhKeyDeriveParams: {
    name: NAME,
    public: [
      convertKey,
      true,
      (key, { name }) => {
        const own = cryptoKeySlots(key);
        if (own.type !== 'public') throw failure('algorithm.public must be a public key', 'InvalidAccessError');
        if (own.algorithm.name.toUpperCase() !== name.toUpperCase()) {
          throw failure(`algorithm.public must be an ${name.toUpperCase()} key`, 'InvalidAccessError');
        }
      },
    ],
  },
});

const algorithm = { generate, import: importKey, export: exportKey };
const signing = { ...algorithm, sign: signWith, verify: verifyWith };
const algorithms = { __proto__: null };
for (const [name, keys, importing, using] of [
  ['RSASSA-PKCS1-v1_5', 'RsaHashedKeyGenParams', 'RsaHashedImportParams', null],
  ['RSA-PSS', 'RsaHashedKeyGenParams', 'RsaHashedImportParams', 'RsaPssParams'],
  ['RSA-OAEP', 'RsaHashedKeyGenParams', 'RsaHashedImportParams', 'RsaOaepParams'],
  ['ECDSA', 'EcKeyGenParams', 'EcKeyImportParams', 'EcdsaParams'],
  ['ECDH', 'EcKeyGenParams', 'EcKeyImportParams', 'EcdhKeyDeriveParams'],
  ['Ed25519', null, null, null],
  ['X25519', null, null, 'EcdhKeyDeriveParams'],
  ['Ed448', null, null, 'Ed448Params'],
  ['X448', null, null, 'EcdhKeyDeriveParams'],
]) {
  support('generateKey', name, keys);
  support('importKey', name, importing);
  const derives = using === 'EcdhKeyDeriveParams';
  support(derives ? 'deriveBits' : name === 'RSA-OAEP' ? 'encrypt' : 'sign', name, using);
  algorithms[name] = derives ? { ...algorithm, derive } : name === 'RSA-OAEP' ? { ...algorithm, cipher } : signing;
}

provide('webKeys', algorithms);
