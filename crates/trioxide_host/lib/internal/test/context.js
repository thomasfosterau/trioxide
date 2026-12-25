// What a test gets as its argument.

import assert from 'assert';
import { checkFunction, checkInteger, checkNumber, checkObject, invalidArgumentType, outOfRange } from 'internal/errors';
import { assertions } from 'internal/test/assertions';
import { CODE_FAILURE, testFailure, TIMEOUT_FAILURE } from 'internal/test/failure';
import { MockTracker } from 'internal/test/mock';
import { SnapshotManager } from 'internal/test/snapshot';

// Those of the program may be mocked.
const { clearTimeout, setTimeout } = globalThis;

const TIMEOUT_MAX = 2 ** 31 - 1;

export function checkTimeout(value, name) {
  checkNumber(value, name);
  if (!(value >= 0 && value <= TIMEOUT_MAX)) throw outOfRange(name, `>= 0 && <= ${TIMEOUT_MAX}`, value);
}

/** How many assertions a test says it makes. */
class TestPlan {
  actual = 0;
  #waiting = null;
  #timer = null;

  constructor(count, options = {}) {
    checkInteger(count, 'count', 0, 2 ** 32 - 1);
    checkObject(options, 'options');
    const { wait } = options;
    if (typeof wait === 'number') checkTimeout(wait, 'options.wait');
    else if (wait !== undefined && typeof wait !== 'boolean') {
      throw invalidArgumentType('options.wait', 'one of type boolean or number', wait);
    }
    this.expected = count;
    this.wait = wait;
  }

  /** Returns a promise if it waits for more assertions. */
  check() {
    if (this.actual === this.expected) {
      clearTimeout(this.#timer);
      this.#timer = null;
      this.#waiting?.resolve();
      this.#waiting = null;
      return undefined;
    }
    if (this.wait === undefined || this.wait === false) {
      throw testFailure(`plan expected ${this.expected} assertions but received ${this.actual}`, CODE_FAILURE);
    }
    if (this.#waiting === null) {
      this.#waiting = Promise.withResolvers();
      const { reject } = this.#waiting;
      if (this.wait !== true) {
        this.#timer = setTimeout(() => {
          const counts = `with ${this.actual} assertions when expecting ${this.expected}`;
          reject(testFailure(`plan timed out after ${this.wait}ms ${counts}`, TIMEOUT_FAILURE));
        }, this.wait);
      }
    }
    return this.#waiting.promise;
  }

  count() {
    this.actual++;
    if (this.#waiting) this.check();
  }
}

function assertionsOf(harness) {
  const { map } = assertions;
  if (harness.snapshots === null) {
    harness.snapshots = new SnapshotManager(harness.config.updateSnapshots);
    if (!map.has('snapshot')) map.set('snapshot', harness.snapshots.createAssert());
    if (!map.has('fileSnapshot')) map.set('fileSnapshot', harness.snapshots.createFileAssert());
  }
  return map;
}

function fullNameOf(test) {
  let name = test.name;
  if (test === test.root) return name;
  for (let own = test.parent; own !== own.root; own = own.parent) name = `${own.name} > ${name}`;
  return name;
}

export class TestContext {
  #assert;
  #test;

  constructor(test) {
    this.#test = test;
  }

  get signal() {
    return this.#test.signal;
  }

  get name() {
    return this.#test.name;
  }

  get filePath() {
    return this.#test.entryFile;
  }

  get fullName() {
    return fullNameOf(this.#test);
  }

  get error() {
    return this.#test.error;
  }

  get passed() {
    return this.#test.passed;
  }

  diagnostic(message) {
    this.#test.diagnostic(message);
  }

  plan(count, options = {}) {
    if (this.#test.plan !== null) throw testFailure('cannot set plan more than once', CODE_FAILURE);
    this.#test.plan = new TestPlan(count, options);
  }

  get assert() {
    if (this.#assert === undefined) {
      const { plan } = this.#test;
      const own = { __proto__: null };
      const map = assertionsOf(this.#test.root.harness);
      const add = (name, method) => {
        own[name] = (...args) => {
          plan?.count();
          return Reflect.apply(method, this, args);
        };
      };
      map.forEach((method, name) => add(name, method));
      if (!map.has('ok')) add('ok', assert.ok);
      this.#assert = own;
    }
    return this.#assert;
  }

  get mock() {
    this.#test.mock ??= new MockTracker();
    return this.#test.mock;
  }

  runOnly(value) {
    this.#test.runOnlySubtests = Boolean(value);
  }

  skip(message) {
    this.#test.skip(message);
  }

  todo(message) {
    this.#test.todo(message);
  }

  test(name, options, fn) {
    this.#test.plan?.count();
    return this.#test.createSubtest(false, name, options, fn).start();
  }

  before(fn, options) {
    this.#test.createHook('before', fn, options);
  }

  after(fn, options) {
    this.#test.createHook('after', fn, options);
  }

  beforeEach(fn, options) {
    this.#test.createHook('beforeEach', fn, options);
  }

  afterEach(fn, options) {
    this.#test.createHook('afterEach', fn, options);
  }

  waitFor(condition, options = {}) {
    checkFunction(condition, 'condition');
    checkObject(options, 'options');
    const { interval = 50, timeout = 1000 } = options;
    checkTimeout(interval, 'options.interval');
    checkTimeout(timeout, 'options.timeout');
    const { promise, resolve, reject } = Promise.withResolvers();
    /** The error of the last attempt, in an array since it may be `undefined` */
    let cause;
    let poller;
    const timer = setTimeout(() => {
      clearTimeout(poller);
      const error = new Error('waitFor() timed out');
      if (cause) [error.cause] = cause;
      reject(error);
    }, timeout);
    const poll = async () => {
      try {
        const result = await condition();
        clearTimeout(poller);
        clearTimeout(timer);
        resolve(result);
      } catch (error) {
        cause = [error];
        poller = setTimeout(poll, interval);
      }
    };
    poll();
    return promise;
  }
}

export class SuiteContext {
  #suite;

  constructor(suite) {
    this.#suite = suite;
  }

  get signal() {
    return this.#suite.signal;
  }

  get name() {
    return this.#suite.name;
  }

  get filePath() {
    return this.#suite.entryFile;
  }

  get fullName() {
    return fullNameOf(this.#suite);
  }
}
