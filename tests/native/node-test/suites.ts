// Tests with `node:test` of every outcome. Their report is what is compared.

import assert from 'node:assert/strict';
import { AsyncLocalStorage } from 'node:async_hooks';
import process from 'node:process';
import test, { after, afterEach, before, beforeEach, describe, it, snapshot, suite } from 'node:test';
import { setTimeout as sleep } from 'node:timers/promises';

const log: string[] = [];
const store = new AsyncLocalStorage<string>();

before(() => void log.push('before all'));
after(() => {
  log.push('after all');
  console.error(log.join('\n'));
});

test('passes', () => {});
test('passes later', async () => {
  await sleep(1);
});
test('takes a callback', (t, done) => {
  setImmediate(done);
});
test('fails with a callback', (t, done) => {
  setImmediate(() => done(new Error('called back')));
});
test('takes a callback and returns a promise', async (t, done: () => void) => done());
test('compares # values\\', () => assert.deepEqual({ a: [1, 2] }, { a: [1, 3] }));
test('throws a string', () => {
  throw 'text on\ntwo lines';
});
test('throws an error with a cause and members', () => {
  throw Object.assign(new TypeError('outer', { cause: new Error('inner') }), { code: 'E_OWN', extra: { when: 1 } });
});
test('throws nothing', () => {
  throw null;
});
test(function named() {});
test();
test('is not written yet');

test('is skipped', { skip: true }, () => assert.fail('it ran'));
test('is skipped for a reason', { skip: 'no time # now' }, () => assert.fail('it ran'));
test.skip('is skipped by its method', () => assert.fail('it ran'));
test('skips itself', (t) => t.skip('halfway'));
test('is to be done', { todo: true }, () => assert.fail('not yet'));
test.todo('is to be done by its method');
test('says it is to be done', (t) => t.todo('soon'));

test('has subtests', async (t) => {
  const order: string[] = [];
  t.beforeEach((own) => void order.push(`before ${(own as unknown as { name: string }).name}`));
  t.afterEach(() => void order.push('after'));
  t.after(() => void order.push('end'));
  await t.test('first', async (own) => {
    order.push(own.fullName);
    await own.test('inside', (inner) => void order.push(inner.fullName));
  });
  await t.test('second', () => assert.equal(1, 2));
  order.push(t.name);
  log.push(...order);
});

test('ends before its subtest', (t) => {
  t.test('is cancelled', () => sleep(20));
});

test('runs subtests at once', { concurrency: true }, async (t) => {
  const order: string[] = [];
  await Promise.all([
    t.test('slow', async () => {
      await sleep(15);
      order.push('slow');
    }),
    t.test('fast', async () => {
      await sleep(1);
      order.push('fast');
    }),
  ]);
  t.diagnostic(order.join(', '));
});

suite('a suite', () => {
  before(() => void log.push('before suite'));
  after(() => void log.push('after suite'));
  beforeEach(() => void log.push('before each'));
  afterEach(() => void log.push('after each'));
  it('has a test', () => void log.push('test 1'));
  it('has another', () => void log.push('test 2'));
  describe('inside', () => {
    beforeEach(() => void log.push('before each inside'));
    it('fails', () => assert.ok(false, 'as it should'));
  });
});
describe('a suite that throws', () => {
  it('has a test', () => {});
  throw new Error('while it is built');
});
describe.skip('a suite that is skipped', () => {
  it('has a test', () => assert.fail('it ran'));
});
describe('a suite with a hook that fails', () => {
  before(() => {
    throw new RangeError('in the hook');
  });
  it('does not run', () => void log.push('it ran'));
});
describe('a suite whose tests have a hook that fails', () => {
  beforeEach(async () => {
    throw new Error('before each');
  });
  it('fails for it', () => void log.push('it ran'));
});

test('plans', async (t) => {
  await t.test('as many as it makes', (own) => {
    own.plan(2);
    own.assert.equal(1, 1);
    own.assert.ok(true);
  });
  await t.test('too many', (own) => {
    own.plan(3);
    own.assert.strictEqual(1, 1);
  });
  await t.test('subtests', { plan: 1 }, (own) => own.test('counts', () => {}));
  await t.test('what comes later', (own) => {
    own.plan(1, { wait: 1000 });
    setTimeout(() => own.assert.ok(true), 5);
  });
  await t.test('what never comes', (own) => own.plan(1, { wait: 5 }));
  await t.test('twice', (own) => {
    own.plan(1);
    own.plan(1);
  });
});

test('takes too long', { timeout: 10 }, (t) => sleep(5000, undefined, { signal: t.signal }));
test('is aborted', { signal: AbortSignal.abort() }, () => {});
test('is aborted while it runs', async (t) => {
  const controller = new AbortController();
  const result = t.test('inside', { signal: controller.signal }, (own) => {
    own.signal.addEventListener('abort', () => log.push('heard of it'));
    return sleep(5000, undefined, { signal: own.signal });
  });
  controller.abort(new Error('enough'));
  await result;
});

test('throws from a timer', async () => {
  setTimeout(() => {
    throw new Error('from a timer');
  }, 1);
  await sleep(20);
});
test('leaves a rejection', async () => {
  Promise.reject(new Error('unhandled'));
  await sleep(5);
});
test('throws after it ended', () => {
  setTimeout(() => {
    throw new Error('too late');
  }, 1);
});
test('hears of that', () => sleep(20));

test('waits for a condition', async (t) => {
  let calls = 0;
  const result = await t.waitFor(
    () => {
      calls++;
      if (calls < 3) throw new Error('not yet');
      return calls;
    },
    { interval: 1 },
  );
  assert.equal(result, 3);
  await assert.rejects(
    t.waitFor(() => assert.fail('never'), { interval: 1, timeout: 10 }),
    { message: 'waitFor() timed out' },
  );
});

test('keeps the async context', () =>
  store.run('outer', () =>
    test('of what made it', async () => {
      await sleep(1);
      assert.equal(store.getStore(), 'outer');
    }),
  ));

test('tells what it knows', (t) => {
  assert.equal(typeof t.filePath, 'string');
  assert.deepEqual([t.name, t.fullName, t.passed, t.error], ['tells what it knows', 'tells what it knows', false, null]);
  t.after(() => log.push(`passed: ${t.passed}`));
});

for (const [name, options] of Object.entries({
  concurrency: { concurrency: 'many' },
  timeout: { timeout: -1 },
  signal: { signal: {} },
})) {
  try {
    test(name, options as object);
  } catch (error) {
    log.push(`${(error as { code: string }).code}: ${(error as Error).message}`);
  }
}

snapshot.setResolveSnapshotPath(() => process.env.SNAPSHOTS ?? '/nowhere/it.snapshot');
test('has snapshots', async (t) => {
  t.assert.snapshot({ a: 1, text: '`${x}` \\ and "quotes"\n' });
  t.assert.snapshot('a second');
  await t.test('of its `own`\n${name}', (own) => own.assert.snapshot([1, 2, 3]));
  t.assert.snapshot(5, { serializers: [(value: number) => value + 1, String] });
});
test('has a snapshot in a file', (t) => {
  t.assert.fileSnapshot({ a: 1 }, process.env.SNAPSHOT_FILE ?? '/nowhere/file.json');
});
