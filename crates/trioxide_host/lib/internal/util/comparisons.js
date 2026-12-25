// Deep equality, for node:assert and `util.isDeepStrictEqual`.
//
// Values are compared strictly (`===` and prototypes), loosely (`==`), or partially: strictly,
// but the first value may have more than the second.

import { provide } from 'internal/optional';
import { types } from 'internal/util/types';
import { kind as slots } from 'native:util';

const STRICT = 0;
const LOOSE = 1;
const PARTIAL = 2;

const hasOwn = Object.hasOwn;
const hasEnumerable = (object, key) => Object.prototype.propertyIsEnumerable.call(object, key);
const tagOf = (value) => Object.prototype.toString.call(value);
const isObject = (value) => typeof value === 'object' && value !== null;
const isNaN = (value) => value !== value;
const bytesOf = (view) => new Uint8Array(view.buffer, view.byteOffset, view.byteLength);
const isIndex = (key) => String(key >>> 0) === key && key >>> 0 !== 0xffffffff;

/** What kind of object a value is. A proxy is compared like any object. */
function kind(object) {
  const own = slots(object);
  return own === 'Proxy' ? 'Object' : own;
}

/** The enumerable properties, without symbols in the loose mode. */
function keysOf(object, mode, isList) {
  const keys = Object.keys(object).filter((key) => !isList || !isIndex(key));
  if (mode === LOOSE) return keys;
  const symbols = Object.getOwnPropertySymbols(object);
  return [...keys, ...symbols.filter((key) => hasEnumerable(object, key))];
}

/** Whether the items of `b` are among those of `a` in the same order. */
function isSubsequence(a, b) {
  let position = 0;
  for (const item of b) {
    while (position < a.length && !Object.is(a[position], item)) position += 1;
    if (position === a.length) return false;
    position += 1;
  }
  return true;
}

function haveEqualBytes(a, b, mode) {
  if (mode === PARTIAL && a.length > b.length) return isSubsequence(a, b);
  return a.length === b.length && a.every((byte, index) => byte === b[index]);
}

class Comparison {
  #mode;
  /** What each object of `a` is being compared with, further out. */
  #pending = new Map();

  constructor(mode) {
    this.#mode = mode;
  }

  areEqual(a, b) {
    if (a === b) return a !== 0 || this.#mode === LOOSE || Object.is(a, b);
    if (isObject(a) && isObject(b)) return this.#areEqualObjects(a, b);
    if (this.#mode !== LOOSE) return typeof a === 'number' && isNaN(a) && isNaN(b);
    return !isObject(a) && !isObject(b) && (a == b || (isNaN(a) && isNaN(b)));
  }

  #areEqualObjects(a, b) {
    if (this.#mode === STRICT) {
      const isInherited = a.constructor !== undefined && !hasOwn(a, 'constructor');
      if (isInherited ? a.constructor !== b.constructor : Object.getPrototypeOf(a) !== Object.getPrototypeOf(b)) {
        return false;
      }
    }
    if (tagOf(a) !== tagOf(b) || !this.#haveEqualSlots(a, b)) return false;
    const pending = this.#pending.get(a);
    if (pending?.includes(b)) return true;
    if (pending) pending.push(b);
    else this.#pending.set(a, [b]);
    const areEqual = this.#haveEqualProperties(a, b) && this.#haveEqualItems(a, b);
    if (pending) pending.pop();
    else this.#pending.delete(a);
    return areEqual;
  }

  /** What an object is besides its properties and items. */
  #haveEqualSlots(a, b) {
    const isError = kind(a) === 'Error' || a instanceof Error;
    if (isError !== (kind(b) === 'Error' || b instanceof Error)) return false;
    if (isError) return this.#areEqualErrors(a, b);
    if (Array.isArray(a) || Array.isArray(b)) {
      return Array.isArray(a) && Array.isArray(b) && this.#haveFittingSizes(a.length, b.length);
    }
    const mode = this.#mode;
    if (ArrayBuffer.isView(a) || ArrayBuffer.isView(b)) {
      if (kind(a) !== kind(b)) return false;
      const isFloat = kind(a).startsWith('Float');
      if (mode === LOOSE && isFloat) return a.length === b.length && a.every((item, index) => item === b[index]);
      return haveEqualBytes(bytesOf(a), bytesOf(b), mode);
    }
    if (types.isAnyArrayBuffer(a) && types.isAnyArrayBuffer(b)) {
      return haveEqualBytes(new Uint8Array(a), new Uint8Array(b), mode);
    }
    if (kind(a) !== kind(b)) return false;
    switch (kind(a)) {
      case 'Date':
        return Object.is(Date.prototype.getTime.call(a), Date.prototype.getTime.call(b));
      case 'RegExp':
        return a.source === b.source && a.flags === b.flags && a.lastIndex === b.lastIndex;
      case 'Set':
      case 'Map':
        return this.#haveFittingSizes(a.size, b.size);
      case 'BigInt':
      case 'Boolean':
      case 'Number':
      case 'String':
      case 'Symbol': {
        const { valueOf } = globalThis[kind(a)].prototype;
        return Object.is(valueOf.call(a), valueOf.call(b));
      }
      case 'WeakMap':
      case 'WeakSet':
      case 'Promise':
        return kind(a) === 'Promise';
      default:
        return this.#areEqualInstances(a, b);
    }
  }

  /** The library's own classes that keep what they are in private fields. */
  #areEqualInstances(a, b) {
    if (typeof URL === 'function' && a instanceof URL) return b instanceof URL && a.href === b.href;
    if (types.isKeyObject(a)) return types.isKeyObject(b) && a.equals(b);
    if (types.isCryptoKey(a)) {
      return (
        types.isCryptoKey(b) &&
        a.type === b.type &&
        a.extractable === b.extractable &&
        this.areEqual(a.algorithm, b.algorithm) &&
        this.areEqual(a.usages, b.usages)
      );
    }
    return true;
  }

  #haveFittingSizes(a, b) {
    return a === b || (this.#mode === PARTIAL && a > b);
  }

  #areEqualErrors(a, b) {
    const isPartial = this.#mode === PARTIAL;
    for (const name of ['message', 'name', 'cause', 'errors']) {
      // Enumerable ones are among the properties.
      if (hasEnumerable(b, name)) continue;
      if (isPartial && (b[name] === undefined || (name === 'message' && b[name] === ''))) continue;
      if (!this.areEqual(a[name], b[name])) return false;
    }
    return hasOwn(a, 'cause') === hasOwn(b, 'cause') || (isPartial && !hasOwn(b, 'cause'));
  }

  #haveEqualProperties(a, b) {
    const isList = Array.isArray(a) || ArrayBuffer.isView(a);
    const keys = keysOf(b, this.#mode, isList);
    if (this.#mode !== PARTIAL && keys.length !== keysOf(a, this.#mode, isList).length) return false;
    return keys.every((key) => hasEnumerable(a, key) && this.areEqual(a[key], b[key]));
  }

  #haveEqualItems(a, b) {
    if (Array.isArray(a)) return this.#haveEqualElements(a, b);
    if (types.isSet(a)) return this.#haveEqualMembers(a, b);
    return !types.isMap(a) || this.#haveEqualEntries(a, b);
  }

  #haveEqualElements(a, b) {
    if (this.#mode === PARTIAL) {
      const elements = Object.keys(a).filter(isIndex);
      let position = 0;
      for (const index of Object.keys(b).filter(isIndex)) {
        while (position < elements.length && !this.areEqual(a[elements[position]], b[index])) position += 1;
        if (position === elements.length) return false;
        position += 1;
      }
      return true;
    }
    for (let index = 0; index < a.length; index += 1) {
      const isHole = a[index] === undefined && !hasOwn(a, index);
      if (isHole !== (b[index] === undefined && !hasOwn(b, index))) return false;
      if (!isHole && !this.areEqual(a[index], b[index])) return false;
    }
    return true;
  }

  /** Finds an item of `candidates` for each of `wanted`. */
  #canBeMatched(candidates, wanted, areEqual) {
    return wanted.every((item) => {
      const index = candidates.findIndex((candidate) => areEqual(candidate, item));
      if (index !== -1) candidates.splice(index, 1);
      return index !== -1;
    });
  }

  #haveEqualMembers(a, b) {
    const wanted = [...b].filter((item) => !a.has(item));
    if (this.#mode !== LOOSE && wanted.some((item) => !isObject(item))) return false;
    if (wanted.length === 0) return true;
    const candidates = [...a].filter((item) => !b.has(item));
    return this.#canBeMatched(candidates, wanted, (one, other) => this.areEqual(one, other));
  }

  #haveEqualEntries(a, b) {
    const matched = new Set();
    const wanted = [];
    for (const [key, value] of b) {
      if (a.has(key) && this.areEqual(a.get(key), value)) matched.add(key);
      else if (this.#mode !== LOOSE && !isObject(key)) return false;
      else wanted.push([key, value]);
    }
    if (wanted.length === 0) return true;
    const candidates = [...a].filter(([key]) => !matched.has(key));
    return this.#canBeMatched(
      candidates,
      wanted,
      (one, other) => this.areEqual(one[0], other[0]) && this.areEqual(one[1], other[1]),
    );
  }
}

export const isDeepEqual = (a, b) => new Comparison(LOOSE).areEqual(a, b);
export const isDeepStrictEqual = (a, b) => new Comparison(STRICT).areEqual(a, b);
export const isPartialStrictEqual = (a, b) => new Comparison(PARTIAL).areEqual(a, b);

provide('isDeepStrictEqual', isDeepStrictEqual);
