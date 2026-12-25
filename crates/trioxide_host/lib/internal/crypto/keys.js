// KeyObject, and the kind that holds secret keys. The others are in `internal/crypto/asymmetric`.

import { Buffer } from 'buffer';
import { toBytes } from 'internal/crypto/common';
import { cryptoKeySlots } from 'internal/crypto/key';
import { provide, provided, required } from 'internal/optional';
import {
  checkFunction,
  checkInteger,
  checkObject,
  checkString,
  codedError,
  invalidArgumentType,
  invalidArgumentValue,
} from 'internal/errors';
import { equal, fill_random } from 'native:crypto';
import { set_clone_steps } from 'native:util';

/** What only the library can construct a KeyObject with. */
export const INTERNAL = Symbol('internal');

let bytesOf;

export class KeyObject {
  #type;
  #bytes;

  static {
    bytesOf = (value) => (value !== null && typeof value === 'object' && #bytes in value ? value.#bytes : undefined);
  }

  constructor(type, handle, token) {
    if (type !== 'secret' && type !== 'public' && type !== 'private') throw invalidArgumentValue('type', type);
    if (token !== INTERNAL) throw invalidArgumentType('handle', 'of type object', handle);
    this.#type = type;
    this.#bytes = handle;
  }

  get type() {
    return this.#type;
  }

  static from(key) {
    const own = cryptoKeySlots(key);
    if (own === undefined) throw invalidArgumentType('key', 'an instance of CryptoKey', key);
    if (own.type === 'secret') return new SecretKeyObject(own.key);
    return provided('keyObject')(own.type, own.key);
  }

  equals(other) {
    const bytes = bytesOf(other);
    if (bytes === undefined) throw invalidArgumentType('otherKeyObject', 'an instance of KeyObject', other);
    return other.type === this.#type && bytes.length === this.#bytes.length && equal(bytes, this.#bytes);
  }
}
Object.defineProperty(KeyObject.prototype, Symbol.toStringTag, { value: 'KeyObject', configurable: true });
Object.defineProperty(KeyObject, 'length', { value: 2, configurable: true });
set_clone_steps(KeyObject.prototype, {
  name: 'KeyObject',
  clone: (key) => key,
  send: (key) => [key.type, new Uint8Array(bytesOf(key))],
  receive([type, { buffer }]) {
    const bytes = Buffer.from(buffer);
    return type === 'secret' ? new SecretKeyObject(bytes) : required('keyObject', `${type} keys`)(type, bytes);
  },
});

provide('isKeyObject', (value) => value instanceof KeyObject);

class SecretKeyObject extends KeyObject {
  constructor(bytes) {
    super('secret', bytes, INTERNAL);
  }

  get symmetricKeySize() {
    return bytesOf(this).length;
  }

  export(options) {
    if (options !== undefined) {
      checkObject(options, 'options');
      const { format } = options;
      if (format !== undefined && format !== 'buffer' && format !== 'jwk') {
        throw invalidArgumentValue('options.format', format, "must be one of: undefined, 'buffer', 'jwk'");
      }
      if (format === 'jwk') return { kty: 'oct', k: bytesOf(this).toString('base64url') };
    }
    return Buffer.from(bytesOf(this));
  }
}

export const VIEWS = 'ArrayBuffer, Buffer, TypedArray, or DataView';
export const KEYS = 'ArrayBuffer, Buffer, TypedArray, DataView, KeyObject, or CryptoKey';

export const isBytes = (value) => typeof value === 'string' || ArrayBuffer.isView(value) || value instanceof ArrayBuffer;

export function invalidKeyType(type, expected) {
  const message = `Invalid key object type ${type}, expected ${expected}.`;
  return codedError(TypeError, 'ERR_CRYPTO_INVALID_KEY_OBJECT_TYPE', message);
}

/** The bytes of whatever can be the key of an HMAC or a cipher. */
export function secretBytes(key, encoding) {
  const bytes = bytesOf(key) ?? cryptoKeySlots(key)?.key;
  if (bytes !== undefined) {
    if (key.type !== 'secret') throw invalidKeyType(key.type, 'secret');
    return bytes;
  }
  if (!isBytes(key)) throw invalidArgumentType('key', `of type string or an instance of ${KEYS}`, key);
  return toBytes(key, 'key', encoding);
}

/** The bytes of a KeyObject, or nothing for any other value. */
export const keyObjectBytes = (value) => bytesOf(value);

export function createSecretKey(key, encoding) {
  if (!isBytes(key)) {
    // Node leaves out that it can be a string.
    throw invalidArgumentType('key', `an instance of ${VIEWS}`, key);
  }
  const bytes = toBytes(key, 'key', encoding);
  return new SecretKeyObject(ArrayBuffer.isView(bytes) ? copyOf(bytes) : Buffer.from(bytes.slice(0)));
}

const copyOf = ({ buffer, byteOffset, byteLength }) => Buffer.from(buffer.slice(byteOffset, byteOffset + byteLength));

export function generateKeySync(type, options) {
  checkString(type, 'type');
  checkObject(options, 'options');
  const { length } = options;
  if (type === 'hmac') checkInteger(length, 'options.length', 8, 2 ** 31 - 1);
  else if (type !== 'aes') throw invalidArgumentValue('type', type, 'must be a supported key type');
  else if (length !== 128 && length !== 192 && length !== 256) {
    throw invalidArgumentValue('options.length', length, 'must be one of: 128, 192, 256');
  }
  const bytes = Buffer.alloc(length >> 3);
  fill_random(bytes);
  return new SecretKeyObject(bytes);
}

export function generateKey(type, options, callback) {
  if (typeof options === 'function') [callback, options] = [options, undefined];
  checkFunction(callback, 'callback');
  const key = generateKeySync(type, options);
  setImmediate(callback, undefined, key);
}

export function unsupportedDigest(name) {
  return codedError(TypeError, 'ERR_CRYPTO_INVALID_DIGEST', `Invalid digest: ${name}`);
}
