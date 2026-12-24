// node:async_hooks, without hooks: the contexts and what binds functions to them.

import { checkFunction, invalidArgumentType } from 'internal/errors';
import { current, enter } from 'native:async_context';

// A context is a map from each storage to its store, which only `disable` changes once it is one.

export class AsyncLocalStorage {
  #defaultValue;
  #name;

  constructor({ defaultValue, name = '' } = {}) {
    this.#defaultValue = defaultValue;
    this.#name = `${name}`;
  }

  static bind(fn) {
    return AsyncResource.bind(fn);
  }

  static snapshot() {
    return AsyncLocalStorage.bind((run, ...args) => run(...args));
  }

  get name() {
    return this.#name;
  }

  enterWith(store) {
    enter(new Map(current()).set(this, store));
  }

  run(store, callback, ...args) {
    const before = enter(new Map(current()).set(this, store));
    try {
      return callback(...args);
    } finally {
      enter(before);
    }
  }

  exit(callback, ...args) {
    return this.run(undefined, callback, ...args);
  }

  getStore() {
    const context = current();
    return context?.has(this) ? context.get(this) : this.#defaultValue;
  }

  disable() {
    current()?.delete(this);
  }
}

let lastId = 1;
let executing = 1;

/** The code of an asynchronous operation, which runs in the context the resource was made in. */
export class AsyncResource {
  #id = ++lastId;
  #trigger;
  #context = current();

  constructor(type, options = {}) {
    if (typeof type !== 'string') throw invalidArgumentType('type', 'of type string', type);
    this.#trigger = (typeof options === 'number' ? options : options.triggerAsyncId) ?? executing;
  }

  static bind(fn, type = undefined, thisArg = undefined) {
    return new AsyncResource(type || fn?.name || 'bound-anonymous-fn').bind(fn, thisArg);
  }

  runInAsyncScope(fn, thisArg, ...args) {
    const before = enter(this.#context);
    const outer = executing;
    executing = this.#id;
    try {
      return Reflect.apply(fn, thisArg, args);
    } finally {
      executing = outer;
      enter(before);
    }
  }

  bind(fn, thisArg = undefined) {
    checkFunction(fn, 'fn');
    const resource = this;
    const bound = thisArg === undefined
      ? function (...args) {
        return resource.runInAsyncScope(fn, this, ...args);
      }
      : (...args) => resource.runInAsyncScope(fn, thisArg, ...args);
    Object.defineProperty(bound, 'length', { value: fn.length, configurable: true });
    return bound;
  }

  asyncId() {
    return this.#id;
  }

  triggerAsyncId() {
    return this.#trigger;
  }

  emitDestroy() {
    return this;
  }
}

export default { AsyncLocalStorage, AsyncResource };
