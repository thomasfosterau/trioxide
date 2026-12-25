// `CallTracker` of node:assert, which is deprecated. Programs with `node:test` use its mocks.

import { AssertionError } from 'internal/assert/error';
import { checkInteger, codedError, invalidArgumentValue } from 'internal/errors';
import { provide } from 'internal/optional';
import { deprecate } from 'internal/util/deprecate';

/** A function whose calls are counted */
class Tracked {
  constructor(expected, name) {
    Object.assign(this, { calls: [], expected, name, stack: new Error() });
  }

  report() {
    const { calls, expected, name, stack } = this;
    if (calls.length === expected) return undefined;
    return {
      message:
        `Expected the ${name} function to be executed ${expected} time(s) but was executed ${calls.length} time(s).`,
      actual: calls.length,
      expected,
      operator: name,
      stack,
    };
  }
}

class CallTracker {
  #all = [];
  #byFunction = new WeakMap();

  #find(tracked) {
    const found = this.#byFunction.get(tracked);
    if (found === undefined) throw invalidArgumentValue('tracked', tracked, 'is not a tracked function');
    return found;
  }

  reset(tracked) {
    for (const own of tracked === undefined ? this.#all : [this.#find(tracked)]) own.calls = [];
  }

  getCalls(tracked) {
    return Object.freeze(this.#find(tracked).calls.slice());
  }

  calls(fn, expected = 1) {
    if (process._exiting) {
      throw codedError(Error, 'ERR_UNAVAILABLE_DURING_EXIT', 'Cannot call function in process exit handler');
    }
    const [original = () => {}, count] = typeof fn === 'number' ? [undefined, fn] : [fn, expected];
    checkInteger(count, 'expected', 1, 0xffff_ffff);
    const context = new Tracked(count, (fn === original && original.name) || 'calls');
    const tracked = new Proxy(original, {
      __proto__: null,
      apply(target, thisArg, args) {
        context.calls.push(Object.freeze({ thisArg, arguments: Object.freeze(args.slice()) }));
        return Reflect.apply(target, thisArg, args);
      },
    });
    this.#all.push(context);
    this.#byFunction.set(tracked, context);
    return tracked;
  }

  report() {
    return this.#all.map((own) => own.report()).filter((own) => own !== undefined);
  }

  verify() {
    const errors = this.report();
    if (errors.length === 0) return;
    const message = errors.length === 1
      ? errors[0].message
      : 'Functions were not called the expected number of times';
    throw new AssertionError({ message, details: errors });
  }
}

provide('assert/calls', deprecate(CallTracker, 'assert.CallTracker is deprecated.', 'DEP0173'));
