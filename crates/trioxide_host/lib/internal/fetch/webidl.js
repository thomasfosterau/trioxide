// The conversions of Web IDL (https://webidl.spec.whatwg.org) that the classes of fetch use, with
// the messages of undici, whose classes are Node's.

import { find_wide_unit } from 'native:http';
import { inspect } from 'native:util';

export function failure(prefix, message) {
  return new TypeError(`${prefix}: ${message}`);
}

export function notConvertible(prefix, argument, types) {
  const all = types.length === 1 ? '' : ' one of';
  return failure(prefix, `${argument} could not be converted to${all}: ${types.join(', ')}.`);
}

export function illegalInvocation() {
  const error = new TypeError('Illegal invocation');
  error.code = 'ERR_INVALID_THIS';
  return error;
}

export function requireArguments(length, least, name) {
  if (length >= least) return;
  const only = length === 0 ? '' : ' only';
  throw failure(name, `${least} argument${least === 1 ? '' : 's'} required, but${only} ${length} found.`);
}

export function isObject(value) {
  return typeof value === 'function' || (typeof value === 'object' && value !== null);
}

export function show(value) {
  if (isObject(value)) return inspect(value, {});
  return typeof value === 'string' ? `"${value}"` : String(value);
}

export function toDOMString(value, prefix, argument) {
  if (typeof value === 'symbol') {
    throw failure(prefix, `${argument} is a symbol, which cannot be converted to a DOMString.`);
  }
  return String(value);
}

export function toByteString(value, prefix, argument) {
  const text = toDOMString(value, prefix, argument);
  const index = find_wide_unit(text);
  if (index === -1) return text;
  throw new TypeError(
    `Cannot convert argument to a ByteString because the character at index ${index} has a value of ${text.charCodeAt(index)} which is greater than 255.`,
  );
}

export function toUSVString(value) {
  return `${value}`.toWellFormed();
}

// As in undici, a negative number stays negative.
const toInteger = (bits) => (value) => {
  const number = Math.trunc(Number(value));
  return Number.isFinite(number) ? number % 2 ** bits : 0;
};
export const toUnsignedShort = toInteger(16);
export const toUnsignedLong = toInteger(32);

/** `[Clamp] unsigned short` */
export function toClampedShort(value) {
  const number = Math.min(Math.max(Number(value), 0), 2 ** 16 - 1);
  if (Number.isNaN(number)) return 0;
  const [low, rest] = [Math.floor(number), number % 1];
  return rest > 0.5 || (rest === 0.5 && low % 2 === 1) ? low + 1 : low;
}

/** `iterator`, if it is known, gets the values. */
export function toSequence(convert) {
  return (value, prefix, argument, iterator = undefined) => {
    if (!isObject(value)) throw failure(prefix, `${argument} (${show(value)}) is not iterable.`);
    const values = iterator === undefined ? value[Symbol.iterator]?.() : iterator();
    if (values === undefined || typeof values.next !== 'function') {
      throw failure(prefix, `${argument} is not iterable.`);
    }
    const converted = [];
    for (;;) {
      const { done, value: next } = values.next();
      if (done) return converted;
      converted.push(convert(next, prefix, `${argument}[${converted.length}]`));
    }
  };
}

/** Throws unless `value`, which isn't null or undefined, can be a dictionary. */
export function requireDictionary(value, prefix) {
  if (isObject(value)) return;
  throw failure(prefix, `Expected ${String(value)} to be one of: Null, Undefined, Object.`);
}

/** Returns `value` if it is one of an enumeration's. */
export function requireAllowed(value, allowed, prefix) {
  if (allowed.includes(value)) return value;
  throw failure(prefix, `${value} is not an accepted type. Expected one of ${allowed.join(', ')}.`);
}

/** `members` has, by key, `[convert, allowed, defaultValue]`. */
export function toDictionary(members) {
  return (dictionary, prefix, argument) => {
    const converted = {};
    if (dictionary == null) return converted;
    requireDictionary(dictionary, prefix);
    for (const [key, [convert, allowed, defaultValue]] of members) {
      let value = dictionary[key];
      if (value === undefined) value = defaultValue;
      if (value === undefined) continue;
      value = convert(value, prefix, `${argument}.${key}`);
      if (allowed !== undefined) requireAllowed(value, allowed, prefix);
      converted[key] = value;
    }
    return converted;
  };
}

const IteratorPrototype = Object.getPrototypeOf(Object.getPrototypeOf([][Symbol.iterator]()));

/** Gives a class the members of an iterable interface. `entriesOf` returns the pairs of an
 * object, or throws if it isn't one of the class. A class whose pairs aren't in a list has a
 * `prepare`, which gives the prototype of its iterators a `next`, and returns the function that makes
 * one of an object: over its names (0), its values (1) or both (2). */
export function defineIterable(Class, entriesOf, prepare = undefined) {
  const { name } = Class;

  class PairIterator {
    #target;
    #part;
    #index = 0;

    constructor(target, part) {
      this.#target = target;
      this.#part = part;
    }

    next() {
      if (typeof this !== 'object' || this === null || !(#target in this)) {
        throw new TypeError(`'next' called on an object that does not implement interface ${name} Iterator.`);
      }
      const entries = entriesOf(this.#target);
      if (this.#index >= entries.length) return { value: undefined, done: true };
      const entry = entries[this.#index++];
      return { value: this.#part < 2 ? entry[this.#part] : [entry[0], entry[1]], done: false };
    }
  }
  delete PairIterator.prototype.constructor;
  Object.defineProperty(PairIterator.prototype, 'next', { enumerable: true });
  const prototype = prepare === undefined ? PairIterator.prototype : {};
  const begin = prepare?.(prototype) ?? ((target, part) => new PairIterator(target, part));
  Object.setPrototypeOf(prototype, IteratorPrototype);
  Object.defineProperty(prototype, Symbol.toStringTag, { value: `${name} Iterator`, configurable: true });

  const start = (target, part) => {
    entriesOf(target);
    return begin(target, part);
  };
  const methods = {
    keys() {
      return start(this, 0);
    },
    values() {
      return start(this, 1);
    },
    entries() {
      return start(this, 2);
    },
    forEach(callback, thisArg = globalThis.globalThis) {
      entriesOf(this);
      requireArguments(arguments.length, 1, `${name}.forEach`);
      if (typeof callback !== 'function') {
        throw new TypeError(`Failed to execute 'forEach' on '${name}': parameter 1 is not of type 'Function'.`);
      }
      for (const [key, value] of this.entries()) Reflect.apply(callback, thisArg, [value, key, this]);
    },
  };
  Object.assign(Class.prototype, methods);
  Object.defineProperty(Class.prototype, Symbol.iterator, {
    value: methods.entries,
    configurable: true,
    writable: true,
  });
}
