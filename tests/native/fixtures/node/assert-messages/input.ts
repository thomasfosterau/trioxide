import assert, { AssertionError } from 'node:assert';
import { inspect } from 'node:util';

const checks = assert as never as Record<string, (...values: unknown[]) => unknown>;

function show(name: string, ...values: unknown[]): void {
  try {
    checks[name](...values);
    console.log(name, 'holds');
  } catch (error) {
    const { message, generatedMessage, code, operator, actual, expected } = error as AssertionError;
    console.log(`== ${name} ${operator} ${generatedMessage} ${code}\n${message}`);
    console.log(typeof actual, typeof expected);
  }
}

const lines = (count: number, changed = -1) =>
  Array.from({ length: count }, (_, index) => (index === changed ? 'changed' : `line ${index}`));

export function main(): void {
  show('strictEqual', 1, 2);
  show('strictEqual', 0, -0);
  show('strictEqual', 'a longer string than that', 'a longer string than this');
  show('strictEqual', 'short', 'sharp');
  show('strictEqual', 'one\ntwo\nthree', 'one\ntwo\nfour');
  show('strictEqual', [1, 2], [1, 2]);
  show('strictEqual', { a: 1 }, { a: 2 });
  show('strictEqual', 1, 2, 'my message');
  show('strictEqual', null, { a: 1 });
  show('strictEqual', 12345678901234, 1234567890123);
  show('deepStrictEqual', { a: 1, b: { c: 2 } }, { a: 1, b: { c: 3 } });
  show('deepStrictEqual', [1, 2, 3], [1, 2, 3, 4]);
  show('deepStrictEqual', lines(20, 10), lines(20));
  show('deepStrictEqual', lines(12, 0), lines(12, 6));
  show('deepStrictEqual', lines(12, 0), lines(12, 7));
  show('deepStrictEqual', lines(12, 0), lines(12, 8));
  show('deepStrictEqual', new Map([['a', 1]]), new Map([['a', 2]]));
  show('deepStrictEqual', new Set([1]), [1]);
  show('deepStrictEqual', 1, 2, 'my message');
  show('deepStrictEqual', { b: 1, a: 2 }, { a: 2, b: 2 });
  show('deepStrictEqual', Object.create(null), {});
  show('deepEqual', { a: 1 }, { a: 2 });
  show('deepEqual', lines(80), []);
  show('partialDeepStrictEqual', { a: 1, b: 2 }, { a: 2 });
  show('equal', 1, 2);
  show('equal', { a: 1 }, { a: 1 });
  show('equal', 'x'.repeat(600), 'y');
  show('notEqual', 1, 1);
  show('notEqual', 1, 1, 'they are');
  show('notStrictEqual', 1, 1);
  show('notStrictEqual', 'longer', 'longer');
  const object = { a: { b: 1 } };
  show('notStrictEqual', object, object);
  show('notDeepStrictEqual', { a: 1 }, { a: 1 });
  show('notDeepStrictEqual', lines(60), lines(60));
  show('notDeepEqual', { a: 1 }, { a: 1 });
  show('notDeepEqual', { a: 1 }, { a: '1' });
  show('fail');
  show('fail', 'on purpose');
  show('match', 'abc', /x/);
  show('match', 1, /x/);
  show('doesNotMatch', 'abc', /b/, 'no b');
  show('doesNotMatch', 'abc', /b/);
  show('ifError', new Error('oops'));
  show('ifError', 'text');
  show('ok');
  show('ok', 0, 'zero');
  const thrower = () => {
    throw new TypeError('it failed');
  };
  show('throws', () => {});
  show('throws', () => {}, RangeError, 'my message');
  show('throws', thrower, RangeError);
  show('throws', thrower, /other/);
  show('throws', thrower, { message: 'other', name: 'TypeError' });
  show('throws', thrower, { message: 'other' }, 'my message');
  show('throws', thrower, () => false);
  show('throws', thrower, function named() {});
  show('throws', () => { throw 'text'; }, { a: 1 });
  show('throws', () => { throw null; }, RangeError);
  show('doesNotThrow', thrower);
  show('doesNotThrow', thrower, TypeError, 'my message');

  const error = new AssertionError({ actual: 1, expected: 2, operator: 'strictEqual' });
  console.log(error.name, error.code, `${error}`, Object.keys(error), error instanceof Error);
  const own = new AssertionError({ message: 'given', actual: 'x\n'.repeat(20), expected: 1 });
  console.log(own.generatedMessage, inspect(own).split('\n').slice(-20).join('\n').includes('...'));
  const { Assert } = assert as never as { Assert: new (options?: object) => typeof assert };
  const full = new Assert({ diff: 'full' });
  try {
    full.deepEqual(lines(60, 3), lines(60, 50));
  } catch (caught) {
    console.log((caught as Error).message);
  }
  try {
    new Assert({ strict: false }).equal(1, '1');
    new Assert().equal(1, '1');
  } catch (caught) {
    console.log((caught as Error).message);
  }
}
