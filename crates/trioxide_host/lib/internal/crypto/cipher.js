// Cipheriv and Decipheriv: AES with ECB, CBC, CTR and GCM, and ChaCha20-Poly1305.

import { invalidState, opensslError, provided, stringOption, toBytes, toChunk } from 'internal/crypto/common';
import { secretBytes } from 'internal/crypto/keys';
import {
  checkInteger,
  checkObject,
  checkString,
  codedError,
  invalidArgumentType,
  invalidArgumentValue,
} from 'internal/errors';
import { cipher as nativeCipher } from 'native:crypto';
import { StringDecoder } from 'string_decoder';

const Base = provided('Transform') ?? class {};

// What a native cipher does.
const UPDATE = 0;
const FINAL = 1;
const ADD = 2;
const EXPECT = 3;
const TAG = 4;
const PADDING = 5;

const LENGTHS = [128, 192, 256];
/** By mode: the numbers of OpenSSL for each length of key, the sizes of a block and an
 * initialization vector, and the start of the name. */
const MODES = {
  __proto__: null,
  ecb: { nids: [418, 422, 426], blockSize: 16 },
  cbc: { nids: [419, 423, 427], blockSize: 16, ivLength: 16 },
  ctr: { nids: [904, 905, 906], blockSize: 1, ivLength: 16 },
  gcm: { nids: [895, 898, 901], blockSize: 1, ivLength: 12 },
};
const CHACHA = 'chacha20-poly1305';

const all = new Map([[CHACHA, { mode: 'stream', name: CHACHA, nid: 1018, ivLength: 12, keyLength: 32 }]]);
for (const [mode, { nids, blockSize, ivLength }] of Object.entries(MODES)) {
  for (const [index, bits] of LENGTHS.entries()) {
    const own = `aes-${bits}-${mode}`;
    const other = `id-aes${bits}-gcm`;
    const name = mode === 'gcm' ? other : own;
    const info = { mode, name, nid: nids[index], blockSize, ivLength, keyLength: bits / 8 };
    if (ivLength === undefined) delete info.ivLength;
    all.set(own, info);
    if (mode === 'gcm') all.set(other, info);
    if (mode === 'cbc') all.set(`aes${bits}`, info);
  }
}

export const getCiphers = () => [...all.keys()].sort();

export function getCipherInfo(nameOrNid, options) {
  let info;
  if (typeof nameOrNid === 'string') info = all.get(nameOrNid.toLowerCase());
  else if (typeof nameOrNid === 'number') {
    checkInteger(nameOrNid, 'nameOrNid', -(2 ** 31), 2 ** 31 - 1);
    for (const own of all.values()) if (own.nid === nameOrNid) info = own;
  } else throw invalidArgumentType('nameOrNid', 'one of type string or number', nameOrNid);
  if (options !== undefined) checkObject(options, 'options');
  const { keyLength, ivLength } = options ?? {};
  if (keyLength !== undefined) checkInteger(keyLength, 'options.keyLength', -(2 ** 31), 2 ** 31 - 1);
  if (ivLength !== undefined) checkInteger(ivLength, 'options.ivLength', -(2 ** 31), 2 ** 31 - 1);
  if (info === undefined || (keyLength !== undefined && keyLength !== info.keyLength)) return undefined;
  const found = { ...info };
  if (ivLength !== undefined && ivLength !== info.ivLength) {
    if (info.mode !== 'gcm' || ivLength < 1 || ivLength > MOST_IV) return undefined;
    found.ivLength = ivLength;
  }
  return found;
}

/** The longest initialization vector that OpenSSL takes for GCM. */
const MOST_IV = 128;

const isTagLength = (mode, length) =>
  mode === 'gcm' ? length === 4 || length === 8 || (length >= 12 && length <= 16) : length >= 1 && length <= 16;

function invalidTag(length) {
  return codedError(TypeError, 'ERR_CRYPTO_INVALID_AUTH_TAG', `Invalid authentication tag length: ${length}`);
}

function unsignedOption(options, key) {
  const value = options?.[key];
  if (value == null) return undefined;
  if (value >>> 0 !== value) throw invalidArgumentValue(`options.${key}`, value);
  return value;
}

/** Throws the error for what a native cipher says is wrong. */
function checked(result, operation) {
  switch (result) {
    case 'length':
      throw opensslError('1C80006B', 'Provider routines', 'wrong final block length');
    case 'padding':
      throw opensslError('1C800064', 'Provider routines', 'bad decrypt');
    case 'tag':
      throw new Error('Unsupported state or unable to authenticate data');
    case 'state':
      if (operation === 'update') throw new Error('Trying to add data in unsupported state');
      throw invalidState(operation);
    default:
      return result;
  }
}

class Cipher extends Base {
  #state;
  #mode;
  #tagLength;
  #decoder;

  constructor(encrypts, cipher, key, iv, options) {
    super(options);
    const tagLength = unsignedOption(options, 'authTagLength');
    checkString(cipher, 'cipher');
    const ownKey = secretBytes(key, stringOption(options, 'encoding'));
    const ownIv = iv === null ? null : toBytes(iv, 'iv');
    const info = all.get(cipher.toLowerCase());
    if (info === undefined) throw codedError(Error, 'ERR_CRYPTO_UNKNOWN_CIPHER', 'Unknown cipher');
    if (ownKey.byteLength !== info.keyLength) {
      throw codedError(RangeError, 'ERR_CRYPTO_INVALID_KEYLEN', 'Invalid key length');
    }
    const { mode, ivLength = 0 } = info;
    const length = ownIv?.byteLength ?? (ivLength === 0 ? 0 : -1);
    if (mode === 'gcm' ? length < 1 || length > MOST_IV : length !== ivLength) {
      throw codedError(TypeError, 'ERR_CRYPTO_INVALID_IV', 'Invalid initialization vector');
    }
    if (mode === 'gcm' || mode === 'stream') {
      if (tagLength !== undefined && !isTagLength(mode, tagLength)) throw invalidTag(tagLength);
      this.#tagLength = tagLength ?? (mode === 'gcm' && !encrypts ? undefined : 16);
    }
    this.#mode = mode;
    this.#state = nativeCipher(mode, ownKey, ownIv ?? undefined, encrypts);
  }

  #decoded(bytes, encoding, isEnd) {
    if (!encoding || encoding === 'buffer') return bytes;
    const decoder = new StringDecoder(encoding);
    this.#decoder ??= decoder;
    if (decoder.encoding !== this.#decoder.encoding) {
      throw codedError(Error, 'ERR_INTERNAL_ASSERTION', 'Cannot change encoding');
    }
    return isEnd ? this.#decoder.end(bytes) : this.#decoder.write(bytes);
  }

  update(data, inputEncoding, outputEncoding) {
    const bytes = checked(this.#state(UPDATE, toChunk(data, inputEncoding)), 'update');
    return this.#decoded(bytes, outputEncoding, false);
  }

  final(outputEncoding) {
    return this.#decoded(checked(this.#state(FINAL)), outputEncoding, true);
  }

  setAutoPadding(pads) {
    checked(this.#state(PADDING, !!pads), 'setAutoPadding');
    return this;
  }

  setAAD(data, options) {
    const encoding = stringOption(options, 'encoding');
    unsignedOption(options, 'plaintextLength');
    checked(this.#state(ADD, toBytes(data, 'aadbuf', encoding)), 'setAAD');
    return this;
  }

  _transform(chunk, encoding, callback) {
    this.push(this.update(chunk, encoding));
    callback();
  }

  _flush(callback) {
    try {
      this.push(this.final());
    } catch (error) {
      callback(error);
      return;
    }
    callback();
  }

  static tagOf(cipher) {
    const tag = cipher.#state(TAG);
    if (tag === undefined) throw invalidState('getAuthTag');
    return tag.subarray(0, cipher.#tagLength);
  }

  static expect(cipher, tag) {
    const length = tag.byteLength;
    if (cipher.#tagLength === undefined && cipher.#mode !== 'gcm') throw invalidState('setAuthTag');
    if (!isTagLength(cipher.#mode, length) || (cipher.#tagLength ?? length) !== length) throw invalidTag(length);
    checked(cipher.#state(EXPECT, tag), 'setAuthTag');
  }
}

const { tagOf, expect } = Cipher;
delete Cipher.tagOf;
delete Cipher.expect;

export class Cipheriv extends Cipher {
  constructor(cipher, key, iv, options) {
    super(true, cipher, key, iv, options);
  }

  getAuthTag() {
    return tagOf(this);
  }
}

export class Decipheriv extends Cipher {
  constructor(cipher, key, iv, options) {
    super(false, cipher, key, iv, options);
  }

  setAuthTag(tag, encoding) {
    expect(this, toBytes(tag, 'buffer', encoding));
    return this;
  }
}

export const createCipheriv = (cipher, key, iv, options) => new Cipheriv(cipher, key, iv, options);
export const createDecipheriv = (cipher, key, iv, options) => new Decipheriv(cipher, key, iv, options);
