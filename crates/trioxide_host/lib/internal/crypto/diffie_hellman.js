// The Diffie-Hellman key exchange of node:crypto, in groups of numbers modulo a prime. It does what
// OpenSSL does, also with parameters that aren't good.

import { Buffer } from 'buffer';
import { isBuffer, opensslError, toBytes } from 'internal/crypto/common';
import { checkInteger, checkString, codedError, invalidArgumentType } from 'internal/errors';
import { provide } from 'internal/optional';
import { fill_random } from 'native:crypto';
import { generate_prime, is_prime, power } from 'native:primes';

const INT32 = 2 ** 31 - 1;

/** The digits of pi after the first two bits, which the primes of RFC 2409 and RFC 3526 have in
 * their middle. */
const PI =
  'yQ/aoiFowjTExmKLgNwc0SkCTgiKZ8x0Agu+pjsTmyJRSgh5jjQE3e+VGbPNOkMbMCsKbfJfFDdP4TVtbVHCReSFtXZiXn7G' +
  '9ExC6aY37WsL/1y29Aa37e44a/taiZ+lrp8kEXxLH+ZJKGZR7ORbPcIAfLihY78FmNpINhxV05ppFj+o/STPX4NlXSPco62W' +
  'HGLzViCFUrue1SkHcJaWbWcMNU5KvJgE8XRsCMoYIXwykF5GLjbOO+OedywYDoYDmyeDouwHoo+1xV3wb0xSyd4ry/aVWBcY' +
  'OZVJfOqVauUV0iYYmPoFEBVyjlqKqsQtrTMXDQRQejOoVSGr3xy6ZOz7hQRY2+8KiupxV10GDH2zlw+FpuHkx6v1rozbCTPX' +
  'HoyU4EolYZ3O49ImGtLua/Ev+gbZighk2HYCcz7IamRSHysYF3sgDLvhF1d6YV1sdwmIwLrZRuII4k+gdOWrMUPbW/zg/RCO' +
  'S4LRIKkhCAEacjwSp4fm14hxmhC9ulsmmcMnGGr04jwalGg0thUL2iWD6coq1Ezo27vC2wTejvkujvwUH77Kpih8WUdOa8Bd' +
  'mbKWT6CQw6IjO6GGUVvn7R9hKXDO4tevuBvddiFwSBzQBpEn1bBaqZO06piNj93Bhv+33JCmwI9N9DXJNAKEkjbD+rTSfHAm' +
  'wdTcsmAmRt7JdR52Pbo3vfj/lAatnlMO5ds4L0EwAa6walPtkCfYMReXJ7CGWokY2j7b68+bFO1Ezmy6ztS7G9t/FEfmzCVL' +
  'MyBRUSvXr0JvuPQBN4zSv1mDygHGS5Ls8DLqFdFyHQP0gtfObnT+9tVecC9GmAyCtahAMZALHJ5Z58l/vsfo8yOpen42zIi+' +
  'Dx1Ft/9YWsVL1AeyK0FUqsyPbX6/SOHYFMxe0g+AN+CnlxXu8pvjKAah1Yu3xdp29VCqPYofv/DrGcyxoxPVXNpWyewu8pYy' +
  'OH/o1248BGgEPo9mP0hg7hK/LVsLdHTW5pT5Hm2+EVl0o5JvEv7l5Dh3fLapMt+M2L7E0HO5Mbo7yDK2jZ3TAHQfp7+K/Eft' +
  'JXb2k2ukJGY6q2OcWuT1aDQjtHQr8cl4I48Wy+OdZS3j/bi+/ISK2SIiLgSkA3wHE+tXqBoj8Mc0c/xkbOowa0vLyIYvg4Xd' +
  '+p1Lf6LAh+h5aDMD7VvdOgYrPPWzonimbSoT+D9E+C3fMQ7gdKtqNkWX6JmgJV3BZPMcxQhGhR35q0gZXe1+obHVEL1+501z' +
  '+vNrwx7Pomg1kEb064efkkAJQ4tIHGzXiJoALtXuOCvJGQ2m/AJuR5VY5EdWd+mqnjBQ4nZWlN/IH1bogLlucWDJgN2YpXPq';

/** The primes' names, bits and what is added to the digits. */
const GROUPS = {
  __proto__: null,
  modp1: [768, 149686n],
  modp2: [1024, 129093n],
  modp5: [1536, 741804n],
  modp14: [2048, 124476n],
  modp15: [3072, 1690314n],
  modp16: [4096, 240904n],
  modp17: [6144, 929484n],
  modp18: [8192, 4743158n],
};
const MOST_DIGITS = 8192;

/** How many bits private keys have in the groups that OpenSSL knows by their prime. */
const KEY_BITS = { __proto__: null, 1536: 200, 2048: 225, 3072: 275, 4096: 325, 6144: 375, 8192: 400 };

const toNumber = (bytes) => BigInt(`0x${bytes.toString('hex') || '0'}`);

/** The bytes of a value without the zeros they start with. */
function trimmed(value) {
  const bytes = ArrayBuffer.isView(value)
    ? Buffer.from(value.buffer, value.byteOffset, value.byteLength)
    : Buffer.from(value);
  const start = bytes.findIndex((byte) => byte !== 0);
  return Buffer.from(start === -1 ? [] : bytes.subarray(start));
}

const fromNumber = (number) => {
  const digits = number.toString(16);
  return Buffer.from(digits.padStart(digits.length + (digits.length % 2), '0'), 'hex');
};

const bitsOf = (bytes) => (bytes.length === 0 ? 0 : bytes.length * 8 - Math.clz32(bytes[0]) + 24);

function groupPrime([bits, added]) {
  const digits = toNumber(Buffer.from(PI, 'base64')) >> BigInt(MOST_DIGITS - bits);
  return fromNumber((1n << BigInt(bits)) - (1n << BigInt(bits - 64)) - 1n + ((digits + added) << 64n));
}

const known = new Map();
/** Whether a prime is one that OpenSSL knows. */
function isKnown(prime) {
  const bits = bitsOf(prime);
  if (!(bits in KEY_BITS)) return false;
  if (!known.has(bits)) {
    known.set(bits, groupPrime(Object.values(GROUPS).find(([own]) => own === bits)));
  }
  return prime.equals(known.get(bits));
}

const NOT_PRIME = 1;
const NOT_SAFE_PRIME = 2;
const BAD_GENERATOR = 8;
const TOO_SMALL = 128;
const TOO_LARGE = 256;
const [LEAST_BITS, MOST_BITS] = [512, 10_000];

/** What is wrong with parameters, as a set of flags. */
function problemsOf(prime, generator) {
  const bits = bitsOf(prime);
  if (bits > 32_768) throw operationFailed('Checking DH parameters failed');
  if (generator.equals(Buffer.of(2)) && isKnown(prime)) return 0;
  const [p, g] = [toNumber(prime), toNumber(generator)];
  let problems = 0;
  if (p % 2n === 0n) problems |= NOT_PRIME;
  if (g < 2n || g >= p - 1n) problems |= BAD_GENERATOR;
  if (bits < LEAST_BITS) problems |= TOO_SMALL;
  if (bits > MOST_BITS) problems |= TOO_LARGE;
  if (!is_prime(prime, 0)) problems |= NOT_PRIME;
  else if (!is_prime(fromNumber(p >> 1n), 0)) problems |= NOT_SAFE_PRIME;
  return problems;
}

const operationFailed = (message) => codedError(Error, 'ERR_CRYPTO_OPERATION_FAILED', message);
const missing = (kind) =>
  codedError(Error, 'ERR_CRYPTO_INVALID_STATE', `No ${kind} key - did you forget to generate one?`);
const badGenerator = () => opensslError('02800065', 'Diffie-Hellman routines', 'bad generator');

const STRENGTHS = { __proto__: null, 2048: 112, 3072: 128, 4096: 152, 6144: 176, 7680: 192, 8192: 200 };

/** How many bits private keys have if the prime is new, by how hard it is to undo the power. */
function keyBits(bits) {
  const size = bits * Math.LN2;
  const log = Math.log(size);
  const strength = (1.923 * Math.cbrt(size * log * log) - 4.69) / Math.LN2;
  const rounded = STRENGTHS[bits] ?? Math.floor((strength + 4) / 8) * 8;
  return Math.floor((2 * rounded + 24) / 25) * 25;
}

/** A new prime of that many bits, for which the generator makes many numbers. */
function newPrime(bits, generator, done) {
  const [add, rem] = { 2: [24, 23], 5: [60, 59] }[generator] ?? [12, 11];
  return generate_prime(bits, true, Buffer.of(add), Buffer.of(rem), done);
}

const encoded = (bytes, encoding) =>
  (encoding && encoding !== 'buffer' ? bytes.toString(encoding) : bytes);

/** The parameters and keys. One that is zero has no bytes, and only making keys uses it. */
class Exchange {
  prime;
  generator;
  keyBits;
  privateKey;
  publicKey;

  constructor(prime, generator, bits) {
    this.prime = prime;
    this.generator = generator;
    this.keyBits = bits;
  }

  /** The number of bits of a new private key, and whether the highest is always set. */
  #privateBits() {
    if (this.keyBits !== undefined) return [this.keyBits, true];
    if (isKnown(this.prime) && this.generator.equals(Buffer.of(2))) return [KEY_BITS[bitsOf(this.prime)], false];
    return [bitsOf(this.prime) - 2, true];
  }

  generate() {
    const bits = bitsOf(this.prime);
    if (bits < LEAST_BITS || bits > MOST_BITS || this.prime.at(-1) % 2 === 0) {
      throw operationFailed('Key generation failed');
    }
    if (this.privateKey === undefined) {
      const [length, isHighestSet] = this.#privateBits();
      const bytes = Buffer.alloc(Math.ceil(length / 8));
      const highest = 1 << ((length - 1) % 8);
      do {
        fill_random(bytes);
        bytes[0] &= highest * 2 - 1;
        if (isHighestSet) bytes[0] |= highest;
        this.privateKey = trimmed(bytes);
      } while (this.privateKey.length === 0);
    }
    this.publicKey = trimmed(power(this.generator, this.privateKey, this.prime));
    return this.publicKey;
  }

  #check(key) {
    const [other, prime] = [toNumber(key), toNumber(this.prime)];
    if (other <= 1n) throw codedError(RangeError, 'ERR_CRYPTO_INVALID_KEYLEN', 'Supplied key is too small');
    const isFine =
      other < prime - 1n &&
      (!isKnown(this.prime) || trimmed(power(key, fromNumber(prime >> 1n), this.prime)).equals(Buffer.of(1)));
    if (!isFine) throw codedError(RangeError, 'ERR_CRYPTO_INVALID_KEYTYPE', 'Unspecified validation error');
  }

  computeSecret(key) {
    this.#check(key);
    // OpenSSL fails for all of these, which Node doesn't tell.
    if (bitsOf(this.prime) < LEAST_BITS) return Buffer.alloc(this.prime.length);
    const isUsable = bitsOf(this.prime) <= MOST_BITS && this.prime.at(-1) % 2 === 1 && this.privateKey !== undefined;
    if (!isUsable) return Buffer.alloc(0);
    const secret = power(key, this.privateKey, this.prime);
    const number = toNumber(secret);
    return number <= 1n || number === toNumber(this.prime) - 1n ? Buffer.alloc(0) : secret;
  }
}

const exchanges = new WeakMap();
function start(object, exchange, verifyError) {
  exchanges.set(object, exchange);
  Object.defineProperty(object, 'verifyError', { __proto__: null, enumerable: true, value: verifyError });
}

const isBytes = (value) => ArrayBuffer.isView(value) || isBuffer(value);

function checkKind(value, name) {
  if (typeof value === 'string' || isBytes(value)) return;
  const expected = 'one of type number or string or an instance of ArrayBuffer, Buffer, TypedArray, or DataView';
  throw invalidArgumentType(name, expected, value);
}

function DiffieHellman(sizeOrKey, keyEncoding, generator, genEncoding) {
  if (!(this instanceof DiffieHellman)) return new DiffieHellman(sizeOrKey, keyEncoding, generator, genEncoding);
  const isSize = typeof sizeOrKey === 'number';
  if (isSize) checkInteger(sizeOrKey, 'sizeOrKey', -INT32 - 1, INT32);
  else checkKind(sizeOrKey, 'sizeOrKey');
  if (keyEncoding && !Buffer.isEncoding(keyEncoding) && keyEncoding !== 'buffer') {
    [genEncoding, generator, keyEncoding] = [generator, keyEncoding, undefined];
  }
  const prime = isSize ? undefined : trimmed(toBytes(sizeOrKey, 'sizeOrKey', keyEncoding || undefined));
  if (!generator) generator = 2;
  else if (typeof generator === 'number') checkInteger(generator, 'generator', -INT32 - 1, INT32);
  else {
    checkKind(generator, 'generator');
    generator = toBytes(generator, 'generator', genEncoding);
  }

  if (isSize) {
    if (sizeOrKey < 2) throw opensslError('0280007E', 'Diffie-Hellman routines', 'modulus too small');
    if (typeof generator !== 'number') {
      throw codedError(TypeError, 'ERR_INVALID_ARG_TYPE', 'Second argument must be an int32');
    }
  }
  if (typeof generator === 'number' && generator < 2) throw badGenerator();
  const root = typeof generator === 'number' ? fromNumber(BigInt(generator)) : trimmed(generator);
  if (root.length === 0 || root.equals(Buffer.of(1))) throw badGenerator();
  if (!isSize) {
    start(this, new Exchange(prime, root), problemsOf(prime, root));
    return;
  }
  if (sizeOrKey < LEAST_BITS || sizeOrKey > MOST_BITS) {
    throw codedError(TypeError, 'ERR_INVALID_ARG_VALUE', 'Invalid DH parameters');
  }
  start(this, new Exchange(trimmed(newPrime(sizeOrKey, generator)), root, keyBits(sizeOrKey)), 0);
}

function DiffieHellmanGroup(name) {
  if (!(this instanceof DiffieHellmanGroup)) return new DiffieHellmanGroup(name);
  if (typeof name !== 'string') throw codedError(TypeError, 'ERR_INVALID_ARG_TYPE', 'Group name must be a string');
  const group = GROUPS[name.toLowerCase()];
  if (group === undefined) throw codedError(Error, 'ERR_CRYPTO_UNKNOWN_DH_GROUP', 'Unknown DH group');
  start(this, new Exchange(groupPrime(group), Buffer.of(2)), 0);
}

function dhGenerateKeys(encoding) {
  return encoded(exchanges.get(this).generate(), encoding);
}

function dhComputeSecret(key, inEnc, outEnc) {
  return encoded(exchanges.get(this).computeSecret(trimmed(toBytes(key, 'key', inEnc))), outEnc);
}

function dhGetPrime(encoding) {
  const { prime } = exchanges.get(this);
  if (prime.length === 0) throw codedError(Error, 'ERR_CRYPTO_INVALID_STATE', 'p is null');
  return encoded(Buffer.from(prime), encoding);
}

function dhGetGenerator(encoding) {
  return encoded(Buffer.from(exchanges.get(this).generator), encoding);
}

function dhGetPublicKey(encoding) {
  const { publicKey } = exchanges.get(this);
  if (!publicKey?.length) throw missing('public');
  return encoded(Buffer.from(publicKey), encoding);
}

function dhGetPrivateKey(encoding) {
  const { privateKey } = exchanges.get(this);
  if (!privateKey?.length) throw missing('private');
  return encoded(Buffer.from(privateKey), encoding);
}

Object.assign(DiffieHellmanGroup.prototype, {
  generateKeys: dhGenerateKeys,
  computeSecret: dhComputeSecret,
  getPrime: dhGetPrime,
  getGenerator: dhGetGenerator,
  getPublicKey: dhGetPublicKey,
  getPrivateKey: dhGetPrivateKey,
});
Object.assign(DiffieHellman.prototype, DiffieHellmanGroup.prototype, {
  setPublicKey(key, encoding) {
    exchanges.get(this).publicKey = trimmed(toBytes(key, 'key', encoding));
    return this;
  },
  setPrivateKey(key, encoding) {
    exchanges.get(this).privateKey = trimmed(toBytes(key, 'key', encoding));
    return this;
  },
});

function createDiffieHellman(sizeOrKey, keyEncoding, generator, genEncoding) {
  return new DiffieHellman(sizeOrKey, keyEncoding, generator, genEncoding);
}

function createDiffieHellmanGroup(name) {
  return new DiffieHellmanGroup(name);
}

// Keys of type 'dh', for generateKeyPair

const reason = (number, text) => `error:${number}:Diffie-Hellman routines::${text}`;

/** Why there is no key for a prime of that many bits, if there is none. */
function sizeProblem(bits) {
  if (bits < LEAST_BITS) return reason('0280007E', 'modulus too small');
  return bits > MOST_BITS ? reason('02800067', 'modulus too large') : undefined;
}

/** The private key of an exchange that has none yet, or why there is none. `encode` is
 * `key_from_parts`. */
function newKey(exchange, encode) {
  if (exchange.prime.at(-1) % 2 === 0) return 'error:0180006C:bignum routines::no inverse';
  exchange.generate();
  return encode('dh', true, exchange.prime, exchange.generator, exchange.privateKey);
}

function incompatible(first, second) {
  const message = `Option "${first}" cannot be used in combination with option "${second}"`;
  return codedError(TypeError, 'ERR_INCOMPATIBLE_OPTION_PAIR', message);
}

/** Checks the options, and returns the function that returns the key or calls back with it. */
provide('newExchangeKey', (options, encode) => {
  const { group, primeLength, prime, generator } = options;
  const inOne = (make) => (done) => {
    if (done === undefined) return make();
    setImmediate(() => done(make()));
    return undefined;
  };
  if (group != null) {
    for (const other of ['prime', 'primeLength', 'generator']) {
      if (options[other] != null) throw incompatible('group', other);
    }
    checkString(group, 'options.group');
    const known = GROUPS[group.toLowerCase()];
    if (known === undefined) throw codedError(Error, 'ERR_CRYPTO_UNKNOWN_DH_GROUP', 'Unknown DH group');
    return inOne(() => newKey(new Exchange(groupPrime(known), Buffer.of(2)), encode));
  }
  if (prime != null) {
    if (primeLength != null) throw incompatible('prime', 'primeLength');
    if (!ArrayBuffer.isView(prime)) {
      throw invalidArgumentType('options.prime', 'an instance of Buffer, TypedArray, or DataView', prime);
    }
  } else if (primeLength != null) checkInteger(primeLength, 'options.primeLength', 0, INT32);
  else {
    const message = 'At least one of the group, prime, or primeLength options is required';
    throw codedError(TypeError, 'ERR_MISSING_OPTION', message);
  }
  if (generator != null) checkInteger(generator, 'options.generator', 0, INT32);
  const root = generator ?? 2;
  const base = fromNumber(BigInt(root));
  if (prime != null) {
    const modulus = trimmed(prime);
    return inOne(() => sizeProblem(bitsOf(modulus)) ?? newKey(new Exchange(modulus, base), encode));
  }
  const problem = sizeProblem(primeLength) ?? (root < 2 ? reason('02800065', 'bad generator') : undefined);
  if (problem !== undefined) return inOne(() => problem);
  const finish = (made) => newKey(new Exchange(trimmed(made), base, keyBits(primeLength)), encode);
  return (done) =>
    done === undefined ? finish(newPrime(primeLength, root)) : newPrime(primeLength, root, (made) => done(finish(made)));
});

provide('diffieHellman', { DiffieHellman, DiffieHellmanGroup, createDiffieHellman, createDiffieHellmanGroup });
