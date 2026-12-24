// The conversions of Web IDL that `crypto.subtle` uses, and the algorithms it knows with their
// parameters. The messages are Node's.

import { cryptoKeySlots } from 'internal/crypto/key';
import { codedError } from 'internal/errors';

const isObject = (value) => typeof value === 'function' || (typeof value === 'object' && value !== null);

/** `argument` is what to call the value. */
function failure(prefix, argument, message, code = 'ERR_INVALID_ARG_TYPE') {
  return codedError(TypeError, code, `${prefix}: ${argument === '' ? '' : `${argument} `}${message}`);
}

export function requireArguments(length, least, prefix) {
  if (length >= least) return;
  const message = `${least} argument${least === 1 ? '' : 's'} required, but only ${length} present.`;
  throw failure(prefix, '', message, 'ERR_MISSING_ARGS');
}

export function convertString(value, prefix, argument) {
  if (typeof value === 'symbol') {
    throw failure(prefix, argument, 'is a Symbol and cannot be converted to a string.');
  }
  return String(value);
}

export function convertAlgorithmIdentifier(value, prefix, argument) {
  return isObject(value) ? value : convertString(value, prefix, argument);
}

function convertInteger(bits, isEnforced) {
  const most = 2 ** bits - 1;
  return (value, prefix, argument) => {
    if (typeof value === 'bigint' || typeof value === 'symbol') {
      const kind = typeof value === 'bigint' ? 'BigInt' : 'Symbol';
      throw failure(prefix, argument, `is a ${kind} and cannot be converted to a number.`);
    }
    const number = Number(value);
    const whole = Math.trunc(number);
    if (isEnforced) {
      if (!Number.isFinite(number)) throw failure(prefix, argument, 'is not a finite number.');
      if (whole < 0 || whole > most) {
        throw failure(prefix, argument, `is outside the expected range of 0 to ${most}.`, 'ERR_OUT_OF_RANGE');
      }
      return whole;
    }
    if (!Number.isFinite(number) || whole === 0) return 0;
    return whole > 0 && whole <= most ? whole : whole % 2 ** bits;
  };
}

export const convertUnsignedLong = convertInteger(32, false);
const convertOctet = convertInteger(8, true);
const convertLength = convertInteger(16, true);
export const convertLong = convertInteger(32, true);

const isShared = (buffer) => typeof SharedArrayBuffer === 'function' && buffer instanceof SharedArrayBuffer;

export function convertBufferSource(value, prefix, argument) {
  if (ArrayBuffer.isView(value)) {
    if (!isShared(value.buffer)) return value;
    throw failure(prefix, argument, 'is a view on a SharedArrayBuffer, which is not allowed.');
  }
  if (value instanceof ArrayBuffer) return value;
  throw failure(prefix, argument, 'is not instance of ArrayBuffer, Buffer, TypedArray, or DataView.');
}

export function convertKey(value, prefix, argument) {
  if (cryptoKeySlots(value) === undefined) throw failure(prefix, argument, 'is not of type CryptoKey.');
  return value;
}

function convertEnum(name, values) {
  return (value, prefix, argument) => {
    const text = String(value);
    if (values.includes(text)) return text;
    const message = `value '${text}' is not a valid enum value of type ${name}.`;
    throw failure(prefix, argument, message, 'ERR_INVALID_ARG_VALUE');
  };
}

export const convertKeyFormat = convertEnum('KeyFormat', ['raw', 'pkcs8', 'spki', 'jwk']);
const convertKeyUsage = convertEnum('KeyUsage', [
  'encrypt',
  'decrypt',
  'sign',
  'verify',
  'deriveKey',
  'deriveBits',
  'wrapKey',
  'unwrapKey',
]);

function convertSequence(convert) {
  return (value, prefix, argument) => {
    const iterator = isObject(value) ? value[Symbol.iterator]?.() : undefined;
    const converted = [];
    for (;;) {
      const result = iterator?.next?.();
      if (result === undefined) throw failure(prefix, argument, 'can not be converted to sequence.');
      if (result.done === true) return converted;
      converted.push(convert(result.value, prefix, `${argument}, index ${converted.length}`));
    }
  };
}

export const convertKeyUsages = convertSequence(convertKeyUsage);

/** `members` has, by key and in the order of the alphabet, `[convert, isRequired, check]`. */
function convertDictionary(name, members) {
  return (value, prefix, argument) => {
    if (value != null && !isObject(value)) {
      throw failure(prefix, argument, 'can not be converted to a dictionary');
    }
    const converted = {};
    for (const [key, [convert, isRequired, check]] of Object.entries(members)) {
      const member = value?.[key];
      if (member !== undefined) {
        const own = convert(member, prefix, `'${key}' of '${name}' (${argument})`);
        check?.(own, value);
        converted[key] = own;
      } else if (isRequired) {
        const message = `can not be converted to '${name}' because '${key}' is required in '${name}'.`;
        throw failure(prefix, argument, message, 'ERR_MISSING_OPTION');
      }
    }
    return converted;
  };
}

export const convertJsonWebKey = convertDictionary('JsonWebKey', {
  alg: [convertString],
  crv: [convertString],
  d: [convertString],
  dp: [convertString],
  dq: [convertString],
  e: [convertString],
  ext: [(value) => !!value],
  k: [convertString],
  key_ops: [convertSequence(convertString)],
  kty: [convertString],
  n: [convertString],
  p: [convertString],
  q: [convertString],
  qi: [convertString],
  use: [convertString],
  x: [convertString],
  y: [convertString],
});

// Algorithms

const PREFIX = 'Failed to normalize algorithm';
const CONTEXT = 'passed algorithm';

const problem = (message, name) => new DOMException(message, name);

export const NAME = [convertString, true];

const copyBytes = (value, prefix, argument) => {
  const source = convertBufferSource(value, prefix, argument);
  if (!ArrayBuffer.isView(source)) return new Uint8Array(source.slice(0));
  return new Uint8Array(source.buffer, source.byteOffset, source.byteLength).slice();
};

export const BYTES = [copyBytes, true];
export const HASH = [convertAlgorithmIdentifier, true];

const checkBlock = (name) => (bytes) => {
  if (bytes.byteLength !== 16) throw problem(`${name} must contain exactly 16 bytes`, 'OperationError');
};

const AES_LENGTH = [
  convertLength,
  true,
  (length) => {
    if (length !== 128 && length !== 192 && length !== 256) {
      throw problem('AES key length must be 128, 192, or 256 bits', 'OperationError');
    }
  },
];

const HMAC_LENGTH = [
  convertLong,
  false,
  (length) => {
    if (length === 0) throw problem('Zero-length key is not supported', 'DataError');
    if (length % 8) throw problem('Unsupported algorithm.length', 'NotSupportedError');
  },
];

const PARAMETERS = {
  __proto__: null,
  AesCbcParams: { iv: [copyBytes, true, checkBlock('algorithm.iv')], name: NAME },
  AesCtrParams: {
    counter: [copyBytes, true, checkBlock('algorithm.counter')],
    length: [
      convertOctet,
      true,
      (length) => {
        if (length === 0 || length > 128) {
          throw problem('AES-CTR algorithm.length must be between 1 and 128', 'OperationError');
        }
      },
    ],
    name: NAME,
  },
  AesDerivedKeyParams: { length: AES_LENGTH, name: NAME },
  AesGcmParams: {
    additionalData: [copyBytes],
    iv: BYTES,
    name: NAME,
    tagLength: [
      convertOctet,
      false,
      (length) => {
        if (![32, 64, 96, 104, 112, 120, 128].includes(length)) {
          throw problem(`${length} is not a valid AES-GCM tag length`, 'OperationError');
        }
      },
    ],
  },
  AesKeyGenParams: { length: AES_LENGTH, name: NAME },
  HkdfParams: { hash: HASH, info: BYTES, name: NAME, salt: BYTES },
  HmacImportParams: { hash: HASH, length: HMAC_LENGTH, name: NAME },
  HmacKeyGenParams: { hash: HASH, length: HMAC_LENGTH, name: NAME },
  Pbkdf2Params: {
    hash: HASH,
    iterations: [
      convertLong,
      true,
      (count) => {
        if (count === 0) throw problem('iterations cannot be zero', 'OperationError');
      },
    ],
    name: NAME,
    salt: BYTES,
  },
};
const converters = { __proto__: null };

export function defineParameters(parameters) {
  for (const name of Object.keys(parameters)) converters[name] = convertDictionary(name, parameters[name]);
}
defineParameters(PARAMETERS);

const convertAlgorithm = convertDictionary('Algorithm', { name: NAME });

const ALL_AES = (type) => ({ 'AES-CBC': type, 'AES-CTR': type, 'AES-GCM': type, 'AES-KW': type });

/** By operation: the algorithms it can have, and what their parameters are, if any. */
const SUPPORTED = {
  __proto__: null,
  digest: { 'SHA-1': null, 'SHA-256': null, 'SHA-384': null, 'SHA-512': null },
  generateKey: { ...ALL_AES('AesKeyGenParams'), HMAC: 'HmacKeyGenParams' },
  sign: { HMAC: null },
  importKey: { ...ALL_AES(null), HKDF: null, HMAC: 'HmacImportParams', PBKDF2: null },
  deriveBits: { HKDF: 'HkdfParams', PBKDF2: 'Pbkdf2Params' },
  encrypt: { 'AES-CBC': 'AesCbcParams', 'AES-CTR': 'AesCtrParams', 'AES-GCM': 'AesGcmParams' },
  'get key length': { ...ALL_AES('AesDerivedKeyParams'), HKDF: null, HMAC: 'HmacImportParams', PBKDF2: null },
  wrapKey: { 'AES-KW': null },
  unwrapKey: { 'AES-KW': null },
};

/** Adds an algorithm that only some programs have. */
export function support(operation, name, type) {
  SUPPORTED[operation][name] = type;
}

/** Normalizes an algorithm (§18.4.4). */
export function normalize(algorithm, operation) {
  const given = typeof algorithm === 'string' ? { name: algorithm } : algorithm;
  const { name } = convertAlgorithm(given, PREFIX, CONTEXT);
  const supported = SUPPORTED[operation];
  const own = Object.keys(supported).find((known) => known.toUpperCase() === name.toUpperCase());
  if (own === undefined) throw problem('Unrecognized algorithm name', 'NotSupportedError');
  const type = supported[own];
  if (type === null) return { name: own };
  const normalized = converters[type](given, PREFIX, CONTEXT);
  normalized.name = own;
  if (normalized.hash !== undefined) normalized.hash = normalize(normalized.hash, 'digest');
  return normalized;
}
