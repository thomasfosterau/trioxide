// Primes, for node:crypto.

import { Buffer } from 'buffer';
import { isBuffer } from 'internal/crypto/common';
import {
  checkBoolean, checkFunction, checkInteger, checkObject, codedError, invalidArgumentType, outOfRange,
} from 'internal/errors';
import { provide } from 'internal/optional';
import { generate_prime, is_prime } from 'native:primes';

const INT32 = 2 ** 31 - 1;
const none = new Uint8Array();

/** The bytes of a number that may also be a bigint. */
function toBytes(value, name) {
  if (typeof value === 'bigint') {
    if (value < 0) throw outOfRange(name, '>= 0', value);
    const digits = value.toString(16);
    return Buffer.from(digits.padStart(digits.length + (digits.length % 2), '0'), 'hex');
  }
  if (ArrayBuffer.isView(value) || isBuffer(value)) return value;
  const expected = 'of type bigint or an instance of ArrayBuffer, TypedArray, Buffer, or DataView';
  throw invalidArgumentType(name, expected, value);
}

const toBigInt = (bytes) => BigInt(`0x${Buffer.from(bytes).toString('hex') || '0'}`);

/** Checks what a prime should be like, and returns a function that makes one or fails. */
function checkPrimeOptions(size, options) {
  checkObject(options, 'options');
  const { safe = false, bigint = false } = options;
  checkBoolean(safe, 'options.safe');
  checkBoolean(bigint, 'options.bigint');
  const add = options.add === undefined ? undefined : toBytes(options.add, 'options.add');
  const rem = options.rem === undefined ? undefined : toBytes(options.rem, 'options.rem');
  let own = none;
  let left = none;
  if (add !== undefined) {
    const step = toBigInt(add);
    if (step > 0n && step.toString(2).length > size) throw codedError(RangeError, 'ERR_OUT_OF_RANGE', 'invalid options.add');
    if (rem !== undefined && step <= toBigInt(rem)) {
      throw codedError(RangeError, 'ERR_OUT_OF_RANGE', 'invalid options.rem');
    }
    own = add;
    left = rem ?? Buffer.from([safe ? 3 : 1]);
  }
  return (done) => {
    // OpenSSL sets the two highest bits, which leaves out the safe primes 5, 11 and 23.
    if (size < 2 || (add === undefined && safe && size < 6 && size !== 3)) {
      throw new Error('error:01800076:bignum routines::bits too small');
    }
    if (add !== undefined && toBigInt(add) === 0n) throw new Error('error:01800067:bignum routines::div by zero');
    const finish = (bytes) => (bigint ? toBigInt(bytes) : new Uint8Array(bytes).buffer);
    return done === undefined
      ? finish(generate_prime(size, safe, own, left))
      : generate_prime(size, safe, own, left, (bytes) => done(finish(bytes)));
  };
}

function generatePrime(size, options, callback) {
  checkInteger(size, 'size', 1, INT32);
  if (typeof options === 'function') [callback, options] = [options, {}];
  checkFunction(callback, 'callback');
  const generate = checkPrimeOptions(size, options);
  try {
    generate((prime) => callback(undefined, prime));
  } catch (error) {
    setImmediate(callback, error);
  }
}

function generatePrimeSync(size, options = {}) {
  checkInteger(size, 'size', 1, INT32);
  return checkPrimeOptions(size, options)();
}

function checkChecks(options) {
  checkObject(options, 'options');
  const { checks = 0 } = options;
  checkInteger(checks, 'options.checks', 0, INT32);
  return checks;
}

function checkPrime(candidate, options = {}, callback) {
  const bytes = toBytes(candidate, 'candidate');
  if (typeof options === 'function') [callback, options] = [options, {}];
  checkFunction(callback, 'callback');
  is_prime(bytes, checkChecks(options), (isPrime) => callback(undefined, isPrime));
}

function checkPrimeSync(candidate, options = {}) {
  const bytes = toBytes(candidate, 'candidate');
  return is_prime(bytes, checkChecks(options));
}

provide('primes', { checkPrime, checkPrimeSync, generatePrime, generatePrimeSync });
