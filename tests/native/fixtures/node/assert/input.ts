import assert, { AssertionError, deepStrictEqual, strict } from 'node:assert';
import strictly from 'node:assert/strict';

const loose = assert as typeof assert & { partialDeepStrictEqual(a: unknown, b: unknown): void };

function holds(name: string, run: () => unknown): void {
  try {
    run();
    console.log(name, 'holds');
  } catch (error) {
    const { code, name: kind, message } = error as NodeJS.ErrnoException;
    console.log(name, 'fails', kind, code, code === 'ERR_ASSERTION' ? '' : message);
  }
}

function comparisons(): void {
  const symbol = Symbol('s');
  const pairs: [unknown, unknown][] = [
    [1, '1'],
    [NaN, NaN],
    [0, -0],
    [null, undefined],
    [{ a: 1, b: { c: [1, 2] } }, { b: { c: [1, 2] }, a: 1 }],
    [{ a: 1 }, { a: '1' }],
    [{ a: 1, b: 2 }, { a: 1 }],
    [[1, 2, 3], [1, 3]],
    [[1, 2], [2, 1]],
    [[1, , 3], [1, undefined, 3]],
    [Object.assign([1], { x: 1 }), [1]],
    [new Set([1, 2, { a: 1 }]), new Set([{ a: 1 }, 2])],
    [new Set([1, '2']), new Set(['1', 2])],
    [new Set([[1], [2]]), new Set([[2], [1]])],
    [new Map([['a', { x: 1 }], ['b', { x: 2 }]] as never), new Map([['b', { x: 2 }]] as never)],
    [new Map([[{ k: 1 }, 'v']]), new Map([[{ k: 1 }, 'v']])],
    [new Map([[1, 'v']] as never), new Map([['1', 'v']] as never)],
    [new Date(5), new Date(5)],
    [new Date(5), new Date(6)],
    [/a/g, /a/g],
    [/a/g, /a/i],
    [new Error('a'), new Error('a')],
    [new Error('a'), new TypeError('a')],
    [new Error('a', { cause: 1 }), new Error('a')],
    [Object(1), Object(1)],
    [Object('a'), Object('b')],
    [Object(symbol), Object(symbol)],
    [new Uint8Array([1, 2, 3]), new Uint8Array([1, 3])],
    [new Uint8Array([1]), new Int8Array([1])],
    [new Float32Array([0]), new Float32Array([-0])],
    [new ArrayBuffer(2), new ArrayBuffer(2)],
    [{ [symbol]: 1 }, { [symbol]: 2 }],
    [{ [symbol]: 1 }, {}],
    [Object.create(null), {}],
    [new (class A {})(), new (class B {})()],
    [new WeakSet(), new WeakSet()],
    [new URL('http://a/b'), new URL('http://a/b')],
    [new URL('http://a/b'), new URL('http://a/c')],
    [[], {}],
    [() => {}, () => {}],
    ['a', 'a'],
    [new Proxy({ a: 1 }, {}), { a: 1 }],
  ];
  const outcome = (check: (a: unknown, b: unknown) => void, [a, b]: [unknown, unknown]) => {
    try {
      check(a, b);
      return 'y';
    } catch {
      return 'n';
    }
  };
  for (const [index, pair] of pairs.entries()) {
    const { equal, strictEqual, deepEqual, partialDeepStrictEqual } = loose;
    const checks = [equal, strictEqual, deepEqual, deepStrictEqual, partialDeepStrictEqual];
    console.log(index, checks.map((check) => outcome(check, pair)).join(''));
  }
}

class Failure extends Error {
  detail = 7;
}

export async function main(): Promise<void> {
  comparisons();
  const thrower = () => {
    throw new Failure('it failed');
  };
  holds('throws', () => assert.throws(thrower));
  holds('throws class', () => assert.throws(thrower, Failure));
  holds('throws pattern', () => assert.throws(thrower, /failed$/));
  holds('throws object', () => assert.throws(thrower, { message: 'it failed', detail: 7 }));
  holds('throws object pattern', () => assert.throws(thrower, { message: /^it/, name: 'Error' }));
  holds('throws check', () => assert.throws(thrower, (error: Failure) => error.detail === 7));
  holds('throws error', () => assert.throws(thrower, new Failure('it failed')));
  holds('throws string', () => assert.throws(thrower, 'it failed'));
  holds('throws number', () => assert.throws(thrower, 1 as never));
  holds('throws empty', () => assert.throws(thrower, {}));
  holds('throws nothing', () => assert.throws(() => {}));
  holds('throws other', () => assert.throws(thrower, TypeError));
  holds('does not throw', () => assert.doesNotThrow(() => {}));
  holds('does not throw other', () => assert.doesNotThrow(thrower, TypeError));
  holds('not a function', () => assert.throws(1 as never));
  holds('missing', () => (assert.equal as Function)(1));
  holds('match', () => assert.match('abc', /b/));
  holds('does not match', () => assert.doesNotMatch('abc', /b/));
  holds('match pattern', () => assert.match('abc', 'b' as never));
  holds('if error', () => assert.ifError(null));
  holds('if error thrown', () => assert.ifError(new Error('x')));
  holds('own error', () => assert(false, new RangeError('mine')));
  holds('own error of a comparison', () => assert.strictEqual(1, 2, new RangeError('mine')));
  holds('strict', () => strict.equal(1, '1'));
  holds('strictly', () => strictly.deepEqual([1], ['1']));
  holds('not', () => assert.notDeepStrictEqual({ a: 1 }, { a: 1 }));
  await assert.rejects(Promise.reject(new Failure('later')), /later/);
  await assert.rejects(async () => thrower(), Failure);
  await assert.doesNotReject(async () => 1);
  await assert.rejects(assert.rejects(async () => 1), AssertionError);
  await assert.rejects(() => 1 as never).catch((error) => console.log(error.code, error.message));
  await assert.rejects(1 as never).catch((error) => console.log(error.code, error.message));
  console.log(assert.ok === assert, strict.strict === strict, strictly === assert.strict, assert.name);
}
