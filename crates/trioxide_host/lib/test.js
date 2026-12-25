// node:test, for programs that are tests themselves. The flags of Node's that they know are those in
// NODE_OPTIONS (`internal/test/options`).

import { codedError } from 'internal/errors';
import { assertions } from 'internal/test/assertions';
import { after, afterEach, before, beforeEach, suite, test } from 'internal/test/harness';
import { MockTracker } from 'internal/test/mock';
import { snapshot } from 'internal/test/snapshot';

function run() {
  throw codedError(
    Error,
    'ERR_METHOD_NOT_IMPLEMENTED',
    'Compiled programs cannot run test files with `run()`: they run the tests they have themselves',
  );
}

const mock = new MockTracker();
const assert = { __proto__: null, register: assertions.register };

Object.assign(test, {
  after,
  afterEach,
  before,
  beforeEach,
  describe: suite,
  it: test,
  run,
  suite,
  test,
});
for (const [name, value] of Object.entries({ mock, snapshot, assert })) {
  Object.defineProperty(test, name, { configurable: true, enumerable: true, value });
}

export const { skip, todo, only } = test;
export {
  after,
  afterEach,
  assert,
  before,
  beforeEach,
  suite as describe,
  test as it,
  mock,
  run,
  snapshot,
  suite,
  test,
};
export default test;
