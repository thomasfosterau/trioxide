// Tests, their hooks and suites, after `lib/internal/test_runner/test.js` of Node's.

import { addAbortListener } from 'events';
import { AbortError, checkInteger, invalidArgumentType, invalidArgumentValue } from 'internal/errors';
import { checkTimeout, SuiteContext, TestContext } from 'internal/test/context';
import {
  ABORTED,
  CANCELLED_BY_PARENT,
  CODE_FAILURE,
  HOOK_FAILURE,
  isTestFailure,
  SUBTESTS_FAILED,
  testFailure,
  TIMEOUT_FAILURE,
} from 'internal/test/failure';
import { scopeOf } from 'internal/test/scope';
import { TestsStream } from 'internal/test/stream';
import { types } from 'internal/util/types';
import { availableParallelism } from 'os';

// Those of the program may be mocked.
const { clearTimeout, setTimeout } = globalThis;

const HOOKS = ['before', 'after', 'beforeEach', 'afterEach'];

function noop() {}

/** The stream of tests that a filter leaves out */
let silent;

const now = () => process.hrtime.bigint();

/** A function that only runs once, and returns the same each time. */
function once(fn) {
  let result;
  let hasRun = false;
  return function (...args) {
    if (!hasRun) {
      hasRun = true;
      result = Reflect.apply(fn, this, args);
    }
    return result;
  };
}

/** Something to race a test with, which ends when the test is aborted or takes too long. */
function stopTest(timeout, signal) {
  const { promise, resolve } = Promise.withResolvers();
  const listener = addAbortListener(signal, resolve);
  if (timeout === null) return { promise, dispose: () => listener[Symbol.dispose]() };
  const timer = setTimeout(() => resolve(), timeout);
  timer.unref();
  return {
    promise: promise.then(() => {
      throw testFailure(`test timed out after ${timeout}ms`, TIMEOUT_FAILURE);
    }),
    dispose() {
      listener[Symbol.dispose]();
      clearTimeout(timer);
    },
  };
}

/** A callback for a test that takes one, and the promise of its call. */
function deferredCallback() {
  const { promise, resolve, reject } = Promise.withResolvers();
  let calls = 0;
  const callback = (error) => {
    calls++;
    if (calls === 2) throw testFailure('callback invoked multiple times', 'multipleCallbackInvocations');
    if (calls > 1) return undefined;
    return error ? reject(error) : resolve();
  };
  return { promise, callback };
}

function matches(test, patterns) {
  const names = [test.name, test.nameWithAncestors().trim()];
  if (patterns.some((pattern) => names.some((name) => pattern.exec(name) !== null))) return true;
  return Boolean(test.parent) && matches(test.parent, patterns);
}

function countCompleted(test) {
  const { harness } = test.root;
  const { counters } = harness;
  if (test.nesting === 0) counters.topLevel++;
  if (test.reportedType === 'suite') {
    counters.suites++;
    return;
  }
  if (test.skipped) counters.skipped++;
  else if (test.isTodo) counters.todo++;
  else {
    if (test.cancelled) counters.cancelled++;
    else if (test.passed) counters.passed++;
    else counters.failed++;
    if (test.cancelled || !test.passed) harness.success = false;
  }
  counters.tests++;
}

export class Test {
  reportedType = 'test';
  #wasStartReported = false;

  constructor(options) {
    let { fn, name, parent } = options;
    const { concurrency, entryFile, only, timeout, todo, skip, signal, plan } = options;
    if (typeof fn !== 'function') fn = noop;
    // A test without a function has the name of Node's, which is empty.
    if (typeof name !== 'string' || name === '') name = (fn === noop ? '' : fn.name) || '<anonymous>';
    if (!(parent instanceof Test)) parent = null;
    this.runInScope = scopeOf(this);
    this.name = name;
    this.parent = parent;
    this.testNumber = 0;
    this.outputSubtestCount = 0;
    this.diagnostics = [];
    this.filtered = false;
    this.filteredByName = false;
    this.hasOnlyTests = false;

    if (parent === null) {
      this.root = this;
      this.harness = options.harness;
      this.config = this.harness.config;
      this.concurrency = 1;
      this.nesting = 0;
      this.only = this.config.only;
      this.reporter = new TestsStream();
      this.runOnlySubtests = this.only;
      this.childNumber = 0;
      this.timeout = null;
      this.entryFile = entryFile;
      this.loc = entryFile ? { __proto__: null, line: 1, column: 1, file: entryFile } : undefined;
    } else {
      const { harness } = parent.root;
      this.root = parent.root;
      this.harness = null;
      this.config = harness.config;
      this.concurrency = parent.concurrency;
      this.nesting = parent.parent === null ? parent.nesting : parent.nesting + 1;
      this.only = only;
      this.reporter = parent.reporter;
      this.runOnlySubtests = false;
      this.childNumber = parent.subtests.length + 1;
      this.timeout = parent.timeout;
      this.entryFile = parent.entryFile;
      if (harness.isFilteringByName) {
        this.filteredByName = this.willBeFilteredByName();
        if (!this.filteredByName) {
          for (let own = parent; own !== null && own.filteredByName; own = own.parent) own.filteredByName = false;
        }
      }
      if (harness.config.only) {
        if (only) {
          parent.runOnlySubtests = true;
          if (parent === this.root || parent.startTime === null) {
            for (let own = parent; own !== null && !own.hasOnlyTests; own = own.parent) own.hasOnlyTests = true;
          }
        } else if (only === false) {
          fn = noop;
        }
      } else if (only || parent.runOnlySubtests) {
        this.diagnostic("'only' and 'runOnly' require the --test-only command-line option.");
      }
    }

    if (typeof concurrency === 'number') {
      checkInteger(concurrency, 'options.concurrency', 1, 2 ** 32 - 1);
      this.concurrency = concurrency;
    } else if (typeof concurrency === 'boolean') {
      const most = parent === null ? Math.max(availableParallelism() - 1, 1) : Infinity;
      this.concurrency = concurrency ? most : 1;
    } else if (concurrency != null) {
      throw invalidArgumentType('options.concurrency', 'one of type boolean or number', concurrency);
    }
    if (timeout != null && timeout !== Infinity) {
      checkTimeout(timeout, 'options.timeout');
      this.timeout = timeout;
    }
    if (skip) fn = noop;

    this.abortController = new AbortController();
    this.signal = this.abortController.signal;
    if (signal !== undefined && (signal === null || typeof signal !== 'object' || !('aborted' in signal))) {
      throw invalidArgumentType('options.signal', 'an instance of AbortSignal', signal);
    }
    this.outerSignal = signal;
    signal?.addEventListener('abort', this.#abortHandler);

    this.fn = fn;
    this.mock = null;
    this.plan = null;
    this.expectedAssertions = plan;
    this.cancelled = false;
    this.skipped = skip !== undefined && skip !== false;
    this.isTodo = (todo !== undefined && todo !== false) || parent?.isTodo;
    this.startTime = null;
    this.endTime = null;
    this.passed = false;
    this.error = null;
    this.message = [skip, todo].find((reason) => typeof reason === 'string') ?? null;
    this.activeSubtests = 0;
    this.pendingSubtests = [];
    this.readySubtests = new Map();
    this.subtests = [];
    this.waitingOn = 0;
    this.finished = false;
    this.hooks = { __proto__: null, before: [], after: [], beforeEach: [], afterEach: [], ownAfterEachCount: 0 };
  }

  applyFilters() {
    // Errors are never left out.
    if (this.error) return;
    if (this.filteredByName) {
      this.filtered = true;
    } else if (this.config.only && !this.only && !this.hasOnlyTests) {
      const { parent } = this;
      if (parent.runOnlySubtests || parent.hasOnlyTests || this.only === false) this.filtered = true;
    }
  }

  willBeFilteredByName() {
    const { testNamePatterns, testSkipPatterns } = this.config;
    if (testNamePatterns && !matches(this, testNamePatterns)) return true;
    return Boolean(testSkipPatterns) && matches(this, testSkipPatterns);
  }

  nameWithAncestors() {
    return this.parent ? `${this.parent.nameWithAncestors()} ${this.name}` : '';
  }

  hasConcurrency() {
    return this.concurrency > this.activeSubtests;
  }

  async processPendingSubtests() {
    while (this.pendingSubtests.length > 0 && this.hasConcurrency()) {
      const { test, resolve } = this.pendingSubtests.shift();
      test.reporter.dequeue(test.nesting, test.loc, test.name, this.reportedType);
      await test.run();
      resolve();
    }
  }

  /** Reports the subtests that have ended, in their order, up to the first that hasn't. */
  processReadySubtestRange(canSend) {
    const start = this.waitingOn;
    const end = start + this.readySubtests.size;
    for (let number = start; number < end; number++) {
      const subtest = this.readySubtests.get(number);
      if (subtest === undefined) return;
      canSend ||= this.isClearToSend();
      if (!canSend) return;
      subtest.finalize();
      this.readySubtests.delete(number);
    }
  }

  createSubtest(isSuite, name, options, fn, overrides) {
    if (typeof name === 'function') {
      fn = name;
    } else if (name !== null && typeof name === 'object') {
      fn = options;
      options = name;
    } else if (typeof options === 'function') {
      fn = options;
    }
    if (options === null || typeof options !== 'object') options = {};
    // The root reports a test that comes too late for its own parent.
    const isLate = this.finished || this.buildPhaseFinished;
    const parent = isLate ? this.root : this;
    const all = { __proto__: null, fn, name, parent, ...options, ...overrides };
    const test = isSuite ? new Suite(all) : new Test(all);
    if (parent.waitingOn === 0) parent.waitingOn = test.childNumber;
    if (isLate) {
      test.fail(testFailure('test could not be started because its parent finished', 'parentAlreadyFinished'));
    }
    parent.subtests.push(test);
    return test;
  }

  #abortHandler = () => {
    const error = this.outerSignal?.reason || new AbortError('The test was aborted');
    error.failureType = ABORTED;
    this.#cancel(error);
  };

  #cancel(error) {
    if (this.endTime !== null || this.error !== null) return;
    this.fail(
      error || testFailure('test did not finish before its parent and was cancelled', CANCELLED_BY_PARENT),
    );
    this.cancelled = true;
    this.abortController.abort();
  }

  inheritHooks() {
    this.hooks.beforeEach.unshift(...this.parent.hooks.beforeEach);
    this.hooks.afterEach.push(...this.parent.hooks.afterEach);
  }

  createHook(name, fn, options) {
    const hook = new TestHook(fn, { __proto__: null, ...options, parent: this, hookType: name });
    if (name === 'before' || name === 'after') hook.run = once(hook.run);
    if (name === 'before' && this.startTime !== null) {
      hook.run(this.getRunArgs()).then(() => {
        if (hook.error != null) this.fail(hook.error);
      });
    }
    if (name === 'afterEach') {
      // Those of the test itself come before those of what it is in.
      this.hooks.afterEach.splice(this.hooks.ownAfterEachCount, 0, hook);
      this.hooks.ownAfterEachCount++;
    } else {
      this.hooks[name].push(hook);
    }
  }

  fail(error) {
    if (this.error !== null) return;
    this.passed = false;
    this.error = error;
  }

  pass() {
    if (this.error === null) this.passed = true;
  }

  skip(message) {
    this.skipped = true;
    this.message = message;
  }

  todo(message) {
    this.isTodo = true;
    this.message = message;
  }

  diagnostic(message) {
    this.diagnostics.push(message);
  }

  start() {
    this.applyFilters();
    if (this.filtered) {
      silent ??= new TestsStream();
      this.reporter = silent;
      this.run = this.filteredRun;
    } else {
      this.testNumber = ++this.parent.outputSubtestCount;
    }
    this.reporter.enqueue(this.nesting, this.loc, this.name, this.reportedType);
    if (this.root.harness.buildPromise || !this.parent.hasConcurrency()) {
      const { promise, resolve } = Promise.withResolvers();
      this.parent.pendingSubtests.push({ test: this, resolve });
      return promise;
    }
    this.reporter.dequeue(this.nesting, this.loc, this.name, this.reportedType);
    return this.run();
  }

  shouldAbort() {
    if (!this.signal.aborted && !this.outerSignal?.aborted) return false;
    this.#abortHandler();
    return true;
  }

  getRunArgs() {
    return new TestContext(this);
  }

  async runHook(name, context) {
    try {
      for (const hook of this.hooks[name]) {
        await hook.run(context);
        if (hook.error) throw hook.error;
      }
    } catch (error) {
      const failure = testFailure(`failed running ${name} hook`, HOOK_FAILURE);
      failure.cause = isTestFailure(error) ? error.cause : error;
      throw failure;
    }
  }

  async filteredRun() {
    this.pass();
    this.subtests = [];
    this.report = noop;
    queueMicrotask(() => this.postRun());
  }

  /** Calls the test, and returns what tells when it has ended. */
  #call(context) {
    if (this.fn.length !== 2) return Promise.resolve(this.runInScope(this.fn, context, context));
    // It takes a callback, as in Node's older style.
    const { promise, callback } = deferredCallback();
    const result = this.runInScope(this.fn, context, context, callback);
    if (!types.isPromise(result)) return promise;
    this.fail(testFailure('passed a callback but also returned a Promise', 'callbackAndPromisePresent'));
    return result;
  }

  async run() {
    const { parent } = this;
    if (parent !== null) {
      parent.activeSubtests++;
      this.inheritHooks();
    }
    this.startTime ??= now();
    if (this.shouldAbort()) {
      this.postRun();
      return;
    }
    const context = this.getRunArgs();
    if (this.plan === null && this.expectedAssertions) context.plan(this.expectedAssertions);
    const after = async () => {
      if (this.hooks.after.length > 0) await this.runHook('after', context);
    };
    const afterEach = once(async () => {
      if (parent?.hooks.afterEach.length > 0 && !this.skipped) await parent.runHook('afterEach', context);
    });
    let stop;
    try {
      if (parent?.hooks.before.length > 0) await parent.runHook('before', parent.getRunArgs());
      if (parent?.hooks.beforeEach.length > 0 && !this.skipped) await parent.runHook('beforeEach', context);
      stop = stopTest(this.timeout, this.signal);
      await Promise.race([this.#call(context), stop.promise]);
      this.shouldAbort();
      const more = this.plan?.check();
      if (more) await Promise.race([more, stop.promise]);
      this.pass();
      await afterEach();
      await after();
    } catch (error) {
      if (!isTestFailure(error)) this.fail(testFailure(error, CODE_FAILURE));
      else if (error.failureType === TIMEOUT_FAILURE) this.#cancel(error);
      else this.fail(error);
      // The test has failed already, so what these throw doesn't matter.
      try {
        await afterEach();
      } catch {}
      try {
        await after();
      } catch {}
    } finally {
      stop?.dispose();
      // Hooks run again for other tests, and the root is never aborted.
      if (parent !== null) this.abortController.abort();
    }
    // The root ends when the process does, to hear of what tests leave behind.
    if (parent !== null || typeof this.hookType === 'string') this.postRun();
    else if (this.config.forceExit) await this.#exit();
  }

  async #exit() {
    const closed = this.config.destinations.map((destination) => {
      const { promise, resolve } = Promise.withResolvers();
      destination.on('unpipe', () => {
        if (!destination.closed && typeof destination.close === 'function') destination.close(resolve);
        else resolve();
      });
      return promise;
    });
    this.harness.teardown();
    await Promise.all(closed);
    process.exit();
  }

  postRun(pendingError) {
    this.endTime ??= now();
    this.startTime ??= this.endTime;
    this.pendingSubtests = [];
    let failed = 0;
    for (const subtest of this.subtests) {
      if (!subtest.finished) {
        subtest.#cancel(pendingError);
        subtest.postRun(pendingError);
      }
      if (!subtest.passed && !subtest.isTodo) failed++;
    }
    if ((this.passed || this.parent === null) && failed > 0) {
      this.fail(testFailure(`${failed} subtest${failed > 1 ? 's' : ''} failed`, SUBTESTS_FAILED));
    }
    this.outerSignal?.removeEventListener('abort', this.#abortHandler);
    this.mock?.reset();
    if (this.parent === null) {
      this.#reportAll();
      return;
    }
    const { parent } = this;
    if (!this.filtered) {
      const { details, directive } = this.getReportDetails();
      details.passed = this.passed;
      this.testNumber ||= ++parent.outputSubtestCount;
      this.reporter.complete(this.nesting, this.loc, this.testNumber, this.name, details, directive);
      parent.activeSubtests--;
    }
    parent.readySubtests.set(this.childNumber, this);
    parent.processReadySubtestRange(false);
    parent.processPendingSubtests();
  }

  /** Ends the root's report. */
  #reportAll() {
    if (this.reported) return;
    this.reported = true;
    const { harness, loc, nesting, reporter } = this;
    const { counters } = harness;
    const tell = (message) => reporter.diagnostic(nesting, loc, message);
    reporter.plan(nesting, loc, counters.topLevel);
    harness.snapshots?.writeFiles();
    this.diagnostics.forEach(tell);
    const duration = this.duration();
    tell(`tests ${counters.tests}`);
    tell(`suites ${counters.suites}`);
    tell(`pass ${counters.passed}`);
    tell(`fail ${counters.failed}`);
    tell(`cancelled ${counters.cancelled}`);
    tell(`skipped ${counters.skipped}`);
    tell(`todo ${counters.todo}`);
    tell(`duration_ms ${duration}`);
    reporter.summary(nesting, loc?.file, harness.success, counters, duration);
    reporter.end();
  }

  isClearToSend() {
    const { parent } = this;
    return parent === null || (parent.waitingOn === this.childNumber && parent.isClearToSend());
  }

  /** Reports the test, which has ended and whose turn it is. */
  finalize() {
    this.processReadySubtestRange(true);
    this.report();
    this.parent.waitingOn++;
    this.finished = true;
    const { root } = this;
    // This gives `after` hooks a chance to close what keeps the process alive.
    if (this.parent === root && root.waitingOn > root.subtests.length) root.run();
  }

  duration() {
    return Number(this.endTime - this.startTime) / 1_000_000;
  }

  getReportDetails() {
    let directive;
    if (this.skipped) directive = this.reporter.getSkip(this.message);
    else if (this.isTodo) directive = this.reporter.getTodo(this.message);
    const details = { __proto__: null, duration_ms: this.duration(), type: this.reportedType };
    if (!this.passed) details.error = this.error;
    return { details, directive };
  }

  report() {
    countCompleted(this);
    const { loc, name, nesting, reporter, testNumber } = this;
    if (this.outputSubtestCount > 0) reporter.plan(this.subtests[0].nesting, loc, this.outputSubtestCount);
    else this.reportStarted();
    const { details, directive } = this.getReportDetails();
    if (this.passed) reporter.ok(nesting, loc, testNumber, name, details, directive);
    else reporter.fail(nesting, loc, testNumber, name, details, directive);
    for (const message of this.diagnostics) reporter.diagnostic(nesting, loc, message);
  }

  reportStarted() {
    if (this.#wasStartReported || this.parent === null) return;
    this.#wasStartReported = true;
    this.parent.reportStarted();
    this.reporter.start(this.nesting, this.loc, this.name);
  }
}

class TestHook extends Test {
  reportedType = 'hook';
  #context;

  constructor(fn, { hookType, parent, timeout, signal }) {
    if (!HOOKS.includes(hookType)) throw invalidArgumentValue('hook name', hookType);
    super({ __proto__: null, fn, timeout, signal, harness: parent.root.harness });
    this.parentTest = parent;
    this.hookType = hookType;
  }

  run(context) {
    if (this.error && !this.outerSignal?.aborted) {
      this.passed = false;
      this.error = null;
      this.abortController.abort();
      this.abortController = new AbortController();
      this.signal = this.abortController.signal;
    }
    this.#context = context;
    return super.run();
  }

  getRunArgs() {
    return this.#context;
  }

  willBeFilteredByName() {
    return false;
  }

  postRun() {
    const { error, parentTest: parent } = this;
    // Nothing else tells of a failure in an `after` hook of the root's.
    if (!error || parent !== parent.root || this.hookType !== 'after') return;
    if (isTestFailure(error)) error.failureType = HOOK_FAILURE;
    this.endTime ??= now();
    const details = { __proto__: null, duration_ms: this.duration(), error };
    parent.reporter.fail(0, undefined, parent.subtests.length + 1, parent.entryFile, details);
  }
}

export class Suite extends Test {
  reportedType = 'suite';

  constructor(options) {
    super(options);
    if (this.config.testNamePatterns !== null && this.config.testSkipPatterns !== null && !options.skip) {
      this.fn = options.fn || this.fn;
      this.skipped = false;
    }
    this.buildSuite = this.#build();
    this.fn = noop;
  }

  async #build() {
    try {
      const context = this.getRunArgs();
      await this.runInScope(this.fn, context, context);
    } catch (error) {
      this.fail(testFailure(error, CODE_FAILURE));
    }
    this.buildPhaseFinished = true;
  }

  getRunArgs() {
    return new SuiteContext(this);
  }

  async run() {
    this.inheritHooks();
    const context = this.getRunArgs();
    const { parent } = this;
    const after = once(() => this.runHook('after', context));
    let stop;
    try {
      parent.activeSubtests++;
      await this.buildSuite;
      this.startTime = now();
      if (this.shouldAbort()) {
        this.subtests = [];
        this.postRun();
        return;
      }
      if (parent.hooks.before.length > 0) await parent.runHook('before', parent.getRunArgs());
      await this.runHook('before', context);
      stop = stopTest(this.timeout, this.signal);
      const subtests = this.skipped || this.error ? [] : this.subtests;
      await Promise.race([Promise.all(subtests.map((subtest) => subtest.start())), stop.promise]);
      await after();
      this.pass();
    } catch (error) {
      try {
        await after();
      } catch {}
      this.fail(isTestFailure(error) ? error : testFailure(error, CODE_FAILURE));
    } finally {
      stop?.dispose();
    }
    this.postRun();
  }
}
