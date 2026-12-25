// Functions, methods and properties that note how they are used, after `lib/internal/test_runner/mock` of
// Node's. Modules can't be mocked: a compiled program has them built in.

import {
  checkBoolean,
  checkFunction,
  checkInteger,
  checkObject,
  invalidArgumentType,
  invalidArgumentValue,
} from 'internal/errors';
import { required } from 'internal/optional';

function original() {}

function checkKey(value, name) {
  if (typeof value !== 'string' && typeof value !== 'symbol') {
    throw invalidArgumentType(name, 'one of type string or symbol', value);
  }
}

function checkTimes(value) {
  if (value !== Infinity) checkInteger(value, 'options.times', 1);
}

let nextImplementation;
let track;

class MockFunctionContext {
  #calls = [];
  #once = new Map();
  #implementation;
  #restore;
  #times;

  static {
    nextImplementation = (context) => {
      const index = context.#calls.length;
      const implementation = context.#once.get(index) ?? context.#implementation;
      if (index + 1 === context.#times) context.restore();
      context.#once.delete(index);
      return implementation;
    };
    track = (context, call) => context.#calls.push(call);
  }

  constructor(implementation, restore, times) {
    this.#implementation = implementation;
    this.#restore = restore;
    this.#times = times;
  }

  get calls() {
    return this.#calls.slice();
  }

  callCount() {
    return this.#calls.length;
  }

  mockImplementation(implementation) {
    checkFunction(implementation, 'implementation');
    this.#implementation = implementation;
  }

  mockImplementationOnce(implementation, onCall) {
    checkFunction(implementation, 'implementation');
    const next = this.#calls.length;
    const call = onCall ?? next;
    checkInteger(call, 'onCall', next);
    this.#once.set(call, implementation);
  }

  restore() {
    const { descriptor, object, original: own, methodName } = this.#restore;
    if (typeof methodName === 'string') Object.defineProperty(object, methodName, descriptor);
    else this.#implementation = own;
  }

  resetCalls() {
    this.#calls = [];
  }
}

class MockPropertyContext {
  #object;
  #name;
  #value;
  #original;
  #descriptor;
  #accesses = [];
  #once = new Map();

  constructor(object, name, ...values) {
    this.#object = object;
    this.#name = name;
    this.#original = object[name];
    this.#value = values.length > 0 ? values[0] : this.#original;
    this.#descriptor = Object.getOwnPropertyDescriptor(object, name);
    if (!this.#descriptor) throw invalidArgumentValue('propertyName', name, 'is not a property of the object');
    const { configurable, enumerable } = this.#descriptor;
    Object.defineProperty(object, name, {
      configurable,
      enumerable,
      get: () => this.#access('get', this.#value),
      set: this.mockImplementation.bind(this),
    });
  }

  #access(type, value) {
    const index = this.#accesses.length;
    if (this.#once.has(index)) {
      value = this.#once.get(index);
      this.#once.delete(index);
    }
    this.#accesses.push({ __proto__: null, type, value, stack: new Error() });
    return value;
  }

  get accesses() {
    return this.#accesses.slice();
  }

  accessCount() {
    return this.#accesses.length;
  }

  mockImplementation(value) {
    if (!this.#descriptor.writable) throw invalidArgumentValue('propertyName', this.#name, 'cannot be set');
    this.#value = this.#access('set', value);
  }

  mockImplementationOnce(value, onAccess) {
    const next = this.#accesses.length;
    const index = onAccess ?? next;
    checkInteger(index, 'onAccess', next);
    this.#once.set(index, value);
  }

  resetAccesses() {
    this.#accesses = [];
  }

  restore() {
    Object.defineProperty(this.#object, this.#name, { ...this.#descriptor, value: this.#original });
  }
}

const { restore: restoreFunction } = MockFunctionContext.prototype;
const { restore: restoreProperty } = MockPropertyContext.prototype;

function findDescriptor(object, name) {
  for (let host = object; host !== null; host = Object.getPrototypeOf(host)) {
    const descriptor = Object.getOwnPropertyDescriptor(host, name);
    if (descriptor) return descriptor;
  }
  return undefined;
}

/** What gives `mock` besides the properties of the target. */
const withContext = (context) => ({
  __proto__: null,
  get: (target, property, receiver) => (property === 'mock' ? context : Reflect.get(target, property, receiver)),
});

export class MockTracker {
  #mocks = [];
  #timers;

  get timers() {
    if (this.#timers === undefined) {
      const { MockTimers } = required('test/timers', '`mock.timers`');
      this.#timers = new MockTimers();
    }
    return this.#timers;
  }

  fn(target = function () {}, implementation = target, options = {}) {
    if (target !== null && typeof target === 'object') {
      options = target;
      target = function () {};
      implementation = target;
    } else if (implementation !== null && typeof implementation === 'object') {
      options = implementation;
      implementation = target;
    }
    checkFunction(target, 'original');
    checkFunction(implementation, 'implementation');
    checkObject(options, 'options');
    const { times = Infinity } = options;
    checkTimes(times);
    return this.#mock(new MockFunctionContext(implementation, { original: target }, times), target);
  }

  method(object, methodName, implementation = original, options = {}) {
    checkKey(methodName, 'methodName');
    if (typeof object !== 'function') checkObject(object, 'object');
    if (implementation !== null && typeof implementation === 'object') {
      options = implementation;
      implementation = original;
    }
    checkFunction(implementation, 'implementation');
    checkObject(options, 'options');
    const { getter = false, setter = false, times = Infinity } = options;
    checkBoolean(getter, 'options.getter');
    checkBoolean(setter, 'options.setter');
    checkTimes(times);
    if (setter && getter) {
      throw invalidArgumentValue('options.setter', setter, "cannot be used with 'options.getter'");
    }
    const descriptor = findDescriptor(object, methodName);
    const role = getter ? 'get' : setter ? 'set' : 'value';
    const own = descriptor?.[role];
    if (typeof own !== 'function') throw invalidArgumentValue('methodName', own, 'must be a method');
    const context = new MockFunctionContext(
      implementation === original ? own : implementation,
      { descriptor, object, methodName },
      times,
    );
    const mock = this.#mock(context, own);
    Object.defineProperty(object, methodName, { ...descriptor, [role]: mock });
    return mock;
  }

  getter(object, methodName, implementation = original, options = {}) {
    return this.#accessor('getter', object, methodName, implementation, options);
  }

  setter(object, methodName, implementation = original, options = {}) {
    return this.#accessor('setter', object, methodName, implementation, options);
  }

  #accessor(kind, object, methodName, implementation, options) {
    if (implementation !== null && typeof implementation === 'object') {
      options = implementation;
      implementation = original;
    } else {
      checkObject(options, 'options');
    }
    const { [kind]: isOn = true } = options;
    if (isOn === false) throw invalidArgumentValue(`options.${kind}`, isOn, 'cannot be false');
    return this.method(object, methodName, implementation, { ...options, [kind]: isOn });
  }

  property(object, propertyName, ...values) {
    checkObject(object, 'object');
    checkKey(propertyName, 'propertyName');
    const context = new MockPropertyContext(object, propertyName, ...values);
    this.#mocks.push({ context, restore: restoreProperty });
    return new Proxy(object, withContext(context));
  }

  reset() {
    this.restoreAll();
    this.#timers?.reset();
    this.#mocks = [];
  }

  restoreAll() {
    for (const { context, restore } of this.#mocks) Reflect.apply(restore, context, []);
  }

  #mock(context, target) {
    /** Runs what the mock stands for now, and notes the call. */
    const observe = (args, run, describe) => {
      const implementation = nextImplementation(context);
      let result;
      let error;
      try {
        result = run(implementation);
        return result;
      } catch (thrown) {
        error = thrown;
        throw thrown;
      } finally {
        track(context, {
          __proto__: null,
          arguments: args,
          error,
          result,
          stack: new Error(),
          ...describe(result),
        });
      }
    };
    const mock = new Proxy(target, {
      ...withContext(context),
      apply: (_, receiver, args) =>
        observe(
          args,
          (fn) => Reflect.apply(fn, receiver, args),
          () => ({ target: undefined, this: receiver }),
        ),
      construct: (own, args, newTarget) =>
        observe(
          args,
          (fn) => Reflect.construct(fn, args, newTarget),
          (result) => ({ target: own, this: result }),
        ),
    });
    this.#mocks.push({ context, restore: restoreFunction });
    return mock;
  }
}
