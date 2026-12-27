// What the streams of the web platform share. The names are those of the Streams Standard
// (https://streams.spec.whatwg.org), whose abstract operations these modules follow; the messages
// of errors are Node's.
//
// Each public object has a record of its internal slots in a private field. Operations work on
// these records, whose `object` is the public one.

import { codedError } from 'internal/errors';
import { define_global } from 'native:global';
import { inspect as show, set_clone_steps } from 'native:util';

export const custom = Symbol.for('nodejs.util.inspect.custom');

/** What constructors are called with to make an object of a record. */
export const INTERNAL = Symbol('internal');

export function invalidState(message, Base = TypeError) {
  return codedError(Base, 'ERR_INVALID_STATE', `Invalid state: ${message}`);
}

export function invalidThis(name) {
  return codedError(TypeError, 'ERR_INVALID_THIS', `Value of "this" must be of type ${name}`);
}

export function illegalConstructor() {
  return codedError(TypeError, 'ERR_ILLEGAL_CONSTRUCTOR', 'Illegal constructor');
}

export function invalidValue(Base, kind, name, value, reason = 'is invalid') {
  const shown = show(value, {});
  return codedError(Base, 'ERR_INVALID_ARG_VALUE', `The ${kind} '${name}' ${reason}. Received ${shown}`);
}

/** The queue with sizes of a controller. */
export class Queue {
  #values = [];
  #sizes = [];
  #first = 0;
  total = 0;

  get length() {
    return this.#values.length - this.#first;
  }

  push(value, size) {
    this.#values.push(value);
    this.#sizes.push(size);
    this.total += size;
  }

  peek() {
    return this.#values[this.#first];
  }

  /** Puts something else in place of the first value. */
  replace(value, size) {
    this.total += size - this.#sizes[this.#first];
    this.#values[this.#first] = value;
    this.#sizes[this.#first] = size;
  }

  shift() {
    const at = this.#first++;
    const value = this.#values[at];
    this.#values[at] = undefined;
    this.total = Math.max(0, this.total - this.#sizes[at]);
    if (this.#first > 32 && this.#first * 2 > this.#values.length) {
      this.#values = this.#values.slice(this.#first);
      this.#sizes = this.#sizes.slice(this.#first);
      this.#first = 0;
    }
    return value;
  }

  clear() {
    this.#values = [];
    this.#sizes = [];
    this.#first = 0;
    this.total = 0;
  }
}

/** Makes the members of an interface enumerable, and names it. */
export function defineInterface(Class, members) {
  for (const name of members) Object.defineProperty(Class.prototype, name, { enumerable: true });
  Object.defineProperty(Class.prototype, Symbol.toStringTag, { value: Class.name, configurable: true });
}

/**
 * Says how `structuredClone` treats the objects of a class: `clone` copies one. With an empty object
 * they can only be transferred, by those that say how, and with `null` they can't be cloned at all.
 */
export function defineClone(Class, steps) {
  set_clone_steps(Class.prototype, steps);
}

/** Defines globals, as the import of a module does. */
export function defineGlobals(classes) {
  for (const [name, value] of Object.entries(classes)) {
    define_global(name, value);
  }
}
