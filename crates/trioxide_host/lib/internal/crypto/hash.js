// Hash and Hmac.

import { Buffer } from 'buffer';
import { opensslError, provided, stringOption, toChunk } from 'internal/crypto/common';
import { secretBytes, unsupportedDigest } from 'internal/crypto/keys';
import { checkInteger, checkString, codedError, invalidArgumentValue } from 'internal/errors';
import { digest_length, hash as hashAll, hasher } from 'native:crypto';

const Base = provided('Transform') ?? class {};

// What a hasher does.
const UPDATE = 0;
const DIGEST = 1;
const COPY = 2;

const COPIED = Symbol('copied');

function encoded(bytes, encoding) {
  return encoding && Buffer.isEncoding(`${encoding}`) ? bytes.toString(`${encoding}`) : bytes;
}

const finalized = () => codedError(Error, 'ERR_CRYPTO_HASH_FINALIZED', 'Digest already called');

/** The length of a digest, which only some algorithms can choose. */
function lengthOf(algorithm, wanted) {
  const length = digest_length(algorithm);
  if (length === undefined) throw new Error('Digest method not supported');
  if (wanted === undefined || wanted === length) return Math.abs(length);
  if (length > 0) throw opensslError('030000B2', 'digital envelope routines', 'not XOF or invalid length');
  return wanted;
}

export class Hash extends Base {
  #algorithm;
  #length;
  #state;

  constructor(algorithm, options) {
    super(options);
    const wanted = options?.outputLength;
    if (algorithm === COPIED) {
      const { source } = options;
      this.#algorithm = source.#algorithm;
      this.#state = source.#state(COPY);
    } else {
      checkString(algorithm, 'algorithm');
      this.#algorithm = algorithm;
    }
    if (wanted !== undefined) checkInteger(wanted, 'options.outputLength', 0, 2 ** 32 - 1);
    this.#length = lengthOf(this.#algorithm, wanted);
    this.#state ??= hasher(algorithm);
  }

  copy(options) {
    if (this.#state === undefined) throw finalized();
    return new Hash(COPIED, { ...options, source: this });
  }

  update(data, encoding) {
    if (this.#state === undefined) throw finalized();
    this.#state(UPDATE, toChunk(data, encoding));
    return this;
  }

  digest(outputEncoding) {
    if (this.#state === undefined) throw finalized();
    const bytes = this.#state(DIGEST, this.#length);
    this.#state = undefined;
    return encoded(bytes, outputEncoding);
  }

  _transform(chunk, encoding, callback) {
    this.#state(UPDATE, toChunk(chunk, encoding));
    callback();
  }

  _flush(callback) {
    this.push(this.#state(DIGEST, this.#length));
    callback();
  }
}

export class Hmac extends Base {
  #state;

  constructor(algorithm, key, options) {
    super(options);
    checkString(algorithm, 'hmac');
    const bytes = secretBytes(key, stringOption(options, 'encoding'));
    if (digest_length(algorithm) === undefined) throw unsupportedDigest(algorithm);
    this.#state = hasher(algorithm, bytes);
    if (this.#state === undefined) throw new Error('error:00000000:lib(0)::reason(0)');
  }

  update(data, encoding) {
    if (this.#state === undefined) throw finalized();
    this.#state(UPDATE, toChunk(data, encoding));
    return this;
  }

  digest(outputEncoding) {
    const bytes = this.#state === undefined ? Buffer.alloc(0) : this.#state(DIGEST, 0);
    this.#state = undefined;
    return encoded(bytes, outputEncoding);
  }

  _transform(chunk, encoding, callback) {
    this.#state(UPDATE, toChunk(chunk, encoding));
    callback();
  }

  _flush(callback) {
    this.push(this.#state(DIGEST, 0));
    callback();
  }
}

// These aren't methods that a class shows.
for (const Class of [Hash, Hmac]) {
  for (const name of Object.getOwnPropertyNames(Class.prototype)) {
    if (name !== 'constructor') Object.defineProperty(Class.prototype, name, { enumerable: true });
  }
}

export const createHash = (algorithm, options) => new Hash(algorithm, options);
export const createHmac = (algorithm, key, options) => new Hmac(algorithm, key, options);

export function hash(algorithm, input, outputEncoding = 'hex') {
  checkString(algorithm, 'algorithm');
  const bytes = toChunk(input, 'utf8', 'input');
  checkString(outputEncoding, 'outputEncoding');
  const isBuffer = outputEncoding.toLowerCase() === 'buffer';
  if (!isBuffer && !Buffer.isEncoding(outputEncoding)) throw invalidArgumentValue('outputEncoding', outputEncoding);
  const length = digest_length(algorithm);
  if (length === undefined) throw new Error(`Digest method ${algorithm} is not supported`);
  const digest = hashAll(algorithm, bytes, Math.abs(length));
  return isBuffer ? digest : digest.toString(outputEncoding);
}
