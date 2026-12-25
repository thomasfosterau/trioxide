// The root of the tests of the program, which is made with the first of them.

import { CANCELLED_BY_PARENT, testFailure } from 'internal/test/failure';
import { readOptions } from 'internal/test/options';
import { currentTest, REPORTERS, scopeOf } from 'internal/test/scope';
import { Suite, Test } from 'internal/test/test';

let root;

function errorHandler(event) {
  return (error) => {
    // Without reporters there is nowhere to tell of it, and an error of a reporter's is nobody's test's.
    const test = currentTest();
    if (root.harness.bootstrapPromise || test === REPORTERS) throw error;
    if (test && !test.finished && !test.hookType) {
      test.fail(testFailure(error, event));
      test.abortController.abort();
      return;
    }
    if (test) {
      const name = test.hookType ? `Test hook "${test.hookType}"` : `Test "${test.name}"`;
      root.diagnostic(
        `Error: ${name} generated asynchronous activity after the test ended. This activity created the error ` +
          `"${error}" and would have caused the test to fail, but instead triggered an ${event} event.`,
      );
    } else {
      root.diagnostic(
        'Error: A resource generated asynchronous activity after the test ended. This activity created the error ' +
          `"${error}" which triggered an ${event} event, caught by the test runner.`,
      );
    }
    root.harness.success = false;
    process.exitCode = 1;
  };
}

function watchProcess() {
  const onException = errorHandler('uncaughtException');
  const onRejection = errorHandler('unhandledRejection');
  const onExit = async () => {
    if (root.subtests.length === 0 && (root.hooks.before.length > 0 || root.hooks.after.length > 0)) {
      await root.run();
    }
    root.postRun(
      testFailure('Promise resolution is still pending but the event loop has already resolved', CANCELLED_BY_PARENT),
    );
    process.removeListener('uncaughtException', onException);
    process.removeListener('unhandledRejection', onRejection);
    process.removeListener('beforeExit', onExit);
  };
  process.on('uncaughtException', onException);
  process.on('unhandledRejection', onRejection);
  process.on('beforeExit', onExit);
  return onExit;
}

function createRoot() {
  const config = readOptions();
  const building = Promise.withResolvers();
  const harness = {
    __proto__: null,
    buildPromise: building.promise,
    buildSuites: [],
    isWaitingForBuildPhase: false,
    bootstrapPromise: Promise.resolve(),
    config,
    success: true,
    counters: {
      __proto__: null,
      tests: 0,
      failed: 0,
      passed: 0,
      cancelled: 0,
      skipped: 0,
      todo: 0,
      topLevel: 0,
      suites: 0,
    },
    teardown: null,
    snapshots: null,
    isFilteringByName: Boolean(config.testNamePatterns || config.testSkipPatterns),
    async waitForBuildPhase() {
      if (harness.buildSuites.length > 0) await Promise.all(harness.buildSuites);
      building.resolve();
    },
  };
  root = new Test({ __proto__: null, harness, name: '<root>', entryFile: process.argv[1] });
  harness.teardown = watchProcess();
  root.startTime = process.hrtime.bigint();
  root.reporter.on('test:summary', ({ success }) => {
    if (!success) process.exitCode = 1;
  });
  harness.bootstrapPromise = scopeOf(REPORTERS)(config.setup, config, root.reporter);
  return root;
}

const enclosing = () => currentTest() || root || createRoot();

/** Starts a test once all that the program has at first are known. */
async function startWhenBuilt(subtest) {
  const { harness } = root;
  if (harness.buildPromise) {
    if (harness.bootstrapPromise) {
      await harness.bootstrapPromise;
      harness.bootstrapPromise = null;
    }
    if (subtest.buildSuite) harness.buildSuites.push(subtest.buildSuite);
    if (!harness.isWaitingForBuildPhase) {
      harness.isWaitingForBuildPhase = true;
      queueMicrotask(() => harness.waitForBuildPhase());
    }
    await harness.buildPromise;
    harness.buildPromise = null;
  }
  await subtest.start();
}

function creator(isSuite) {
  const run = (overrides) => (name, options, fn) => {
    const parent = enclosing();
    const subtest = parent.createSubtest(isSuite, name, options, fn, overrides);
    return parent instanceof Suite ? Promise.resolve() : startWhenBuilt(subtest);
  };
  const create = run();
  Object.defineProperty(create, 'name', { value: 'test', configurable: true });
  for (const keyword of ['skip', 'todo', 'only']) create[keyword] = run({ [keyword]: true });
  return create;
}

const hook = (name) => (fn, options) => enclosing().createHook(name, fn, options);

export const test = creator(false);
export const suite = creator(true);
export const before = hook('before');
export const after = hook('after');
export const beforeEach = hook('beforeEach');
export const afterEach = hook('afterEach');
