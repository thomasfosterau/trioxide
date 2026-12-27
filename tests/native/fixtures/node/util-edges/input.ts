// The corners of `node:util` and `node:assert`: equality, arguments that are wrong, warnings.

import assert, { AssertionError } from 'node:assert';
import { setImmediate as immediately, setInterval as every, setTimeout as after } from 'node:timers/promises';
import util, { inspect } from 'node:util';

type Any = any;

function attempt(name: string, run: () => unknown): void {
  try {
    console.log(name, run());
  } catch (error) {
    const { name: kind, code, message } = error as Any;
    console.log(name, 'throws', kind, code, message);
  }
}

function equality(): void {
  const cycle: Any = { a: 1 };
  cycle.self = cycle;
  const other: Any = { a: 1 };
  other.self = other;
  const deeper: Any = { a: 1, self: { a: 1 } };
  deeper.self.self = deeper;
  const sparse = [1, , 3];
  const named = Object.assign([1], { x: 1 });
  const symbol = Symbol('s');
  class Own {
    a = 1;
  }
  const pairs: [string, Any, Any][] = [
    ['cycles', cycle, other],
    ['deeper cycles', cycle, deeper],
    ['holes', sparse, [1, undefined, 3]],
    ['same holes', sparse, [1, , 3]],
    ['named', named, [1]],
    ['zeros', 0, -0],
    ['nan', [NaN], [NaN]],
    ['texts', '1', 1],
    ['boxed', Object('a'), Object('a')],
    ['boxed others', Object(1), Object(2)],
    ['boxed kinds', Object(1), Object('1')],
    ['symbols', { [symbol]: 1 }, { [symbol]: 1 }],
    ['other symbols', { [symbol]: 1 }, { [symbol]: 2 }],
    ['classes', new Own(), { a: 1 }],
    ['dates', new Date(5), new Date(5)],
    ['other dates', new Date(5), new Date(6)],
    ['patterns', /a/g, /a/g],
    ['flags', /a/g, /a/i],
    ['errors', new Error('a'), new Error('a')],
    ['causes', new Error('a', { cause: 1 }), new Error('a', { cause: 2 })],
    ['kinds', new TypeError('a'), new Error('a')],
    ['sets', new Set([1, { a: 1 }, [2]]), new Set([[2], { a: 1 }, 1])],
    ['other sets', new Set([1, { a: 1 }]), new Set([1, { a: 2 }])],
    ['loose sets', new Set([1, '2']), new Set(['1', 2])],
    ['maps', new Map<Any, Any>([[{ k: 1 }, 'v'], ['a', [1]]]), new Map<Any, Any>([['a', [1]], [{ k: 1 }, 'v']])],
    ['other maps', new Map([['a', 1]]), new Map([['a', 2]])],
    ['loose maps', new Map<Any, Any>([[1, 'a']]), new Map<Any, Any>([['1', 'a']])],
    ['bytes', new Uint8Array([1, 2]), new Uint8Array([1, 2])],
    ['views', new Uint8Array([1, 2]), new Int8Array([1, 2])],
    ['floats', new Float64Array([0, NaN]), new Float64Array([-0, NaN])],
    ['buffers', new Uint8Array([1, 2]).buffer, new Uint8Array([1, 3]).buffer],
    ['functions', Math.max, Math.min],
    ['nulls', null, undefined],
    ['null and object', null, {}],
    ['missing', { a: undefined }, {}],
    ['missing other', { a: undefined }, { b: undefined }],
    ['arguments', (function (..._: Any[]) { return arguments; })(1), [1]],
    ['proxies', new Proxy({ a: 1 }, {}), { a: 1 }],
    ['weak maps', new WeakMap(), new WeakMap()],
    ['more', { a: 1, b: { c: [1, 2, 3], d: 4 } }, { b: { c: [1, 3] } }],
    ['more in sets', new Set([1, 2, 3]), new Set([3, 1])],
    ['more in maps', new Map([[1, 2], [3, 4]]), new Map([[3, 4]])],
  ];
  const holds = (check: (a: Any, b: Any) => void, a: Any, b: Any) => {
    try {
      check(a, b);
      return true;
    } catch {
      return false;
    }
  };
  for (const [name, a, b] of pairs) {
    console.log(
      name,
      util.isDeepStrictEqual(a, b),
      holds(assert.deepEqual, a, b),
      holds(assert.notDeepEqual, a, b),
      holds((assert as Any).partialDeepStrictEqual, a, b),
    );
  }
}

function failures(): void {
  const lines = (from: number, to: number) => Array.from({ length: to - from }, (_, index) => `line ${from + index}`);
  attempt('long lists', () => assert.deepStrictEqual(lines(0, 40), [...lines(0, 10), 'x', ...lines(11, 40)]));
  attempt('same looks', () => assert.deepStrictEqual([[1]], [Object.assign(Object.create(Array.prototype), [1])]));
  attempt('identical', () => assert.strictEqual({ a: 1 }, { a: 1 }));
  attempt('functions', () => assert.strictEqual(() => 1, () => 2));
  attempt('texts', () => assert.strictEqual('some words that are long', 'some words that were long'));
  attempt('lines', () => assert.strictEqual('a\nb\nc', 'a\nc\nc'));
  attempt('zero', () => assert.strictEqual(0, -0));
  attempt('not strict', () => assert.notStrictEqual(1, 1));
  attempt('not strict long', () => assert.notDeepStrictEqual(lines(0, 60), lines(0, 60)));
  attempt('loose', () => assert.deepEqual({ a: 1 }, { a: 2 }));
  attempt('not loose', () => assert.notDeepEqual({ a: 1 }, { a: '1' }));
  attempt('equal', () => assert.equal('a'.repeat(600), 'b'));
  attempt('not equal', () => assert.notEqual(1, '1'));
  attempt('message', () => assert.equal(1, 2, 'own message'));
  attempt('error as message', () => assert.equal(1, 2, new RangeError('mine') as Any));
  attempt('missing', () => (assert as Any).equal(1));
  attempt('nothing', () => (assert as Any)());
  attempt('fail', () => assert.fail());
  attempt('fail text', () => assert.fail('text'));
  attempt('if error', () => assert.ifError(new TypeError('')));
  attempt('if text', () => assert.ifError('text'));
  attempt('match', () => assert.match('abc', /x/));
  attempt('match number', () => assert.match(1 as Any, /x/));
  attempt('no match', () => assert.doesNotMatch('abc', /b/));
  attempt('match nothing', () => assert.match('a', 'a' as Any));
  const throwing = (error: unknown) => () => {
    throw error;
  };
  attempt('throws nothing', () => assert.throws(() => {}, TypeError, 'why'));
  attempt('throws other', () => assert.throws(throwing(new Error('a')), TypeError));
  attempt('throws text', () => assert.throws(throwing('a'), Error));
  attempt('throws unlike', () => assert.throws(throwing(new Error('abc')), /x/));
  attempt('throws unlike object', () => assert.throws(throwing(Object.assign(new Error('abc'), { code: 1 })), { code: 2, message: /b/ }));
  attempt('throws empty', () => assert.throws(throwing(new Error('abc')), {}));
  attempt('throws unchecked', () => assert.throws(throwing(new Error('abc')), function check() { return 1 as Any; }));
  attempt('throws same message', () => assert.throws(throwing(new Error('abc')), 'abc'));
  attempt('throws number', () => assert.throws(throwing(1), 1 as Any));
  attempt('throws fine', () => assert.throws(throwing(new Error('abc')), { message: /b/, name: 'Error' }));
  attempt('not a function', () => assert.throws(1 as Any));
  attempt('unwanted', () => assert.doesNotThrow(throwing(new Error('abc')), 'why'));
  attempt('other unwanted', () => assert.doesNotThrow(throwing(new Error('abc')), TypeError));
  attempt('without new', () => (AssertionError as Any)({}));
  attempt('without options', () => new (AssertionError as Any)());
  const error = new AssertionError({ actual: 'x'.repeat(600), expected: 'a\n'.repeat(20), operator: 'strictEqual', message: 'm' });
  console.log(inspect(error).replace(/^ +at .*\n/gm, ''), String(error), Object.keys(error));
  class Mine extends AssertionError {}
  const mine = new Mine({ message: 'm' });
  console.log(mine instanceof Mine, mine.name, mine.generatedMessage);
  console.log(Object.keys(assert), Object.keys(assert.strict), assert.strict.equal === assert.strictEqual);
  console.log(assert.equal.name, assert.equal.length, assert.throws.length, assert.name, assert.strict.name);
}

async function rejections(): Promise<void> {
  const settle = async (name: string, promise: Promise<unknown>) => {
    try {
      console.log(name, await promise);
    } catch (error) {
      const { name: kind, code, message } = error as Any;
      console.log(name, 'rejects', kind, code, message);
    }
  };
  await settle('fine', assert.rejects(Promise.reject(new Error('a')), /a/));
  await settle('function', assert.rejects(async () => { throw new TypeError('a'); }, TypeError));
  await settle('missing', assert.rejects(Promise.resolve(1), TypeError));
  await settle('no promise', assert.rejects((() => 1) as Any));
  await settle('nothing', assert.rejects(1 as Any));
  await settle('unwanted', assert.doesNotReject(Promise.reject(new Error('a'))));
  await settle('wanted', assert.doesNotReject(Promise.resolve(2)));
}

function tracking(): void {
  const tracker = new assert.CallTracker();
  const add = tracker.calls((a: number, b: number) => a + b, 2);
  console.log(add(1, 2), tracker.getCalls(add), tracker.report().length);
  attempt('verify', () => tracker.verify());
  add.call(3 as Any, 4, 5);
  tracker.verify();
  tracker.reset(add);
  console.log(tracker.getCalls(add), tracker.report().map((it: Any) => [it.message, it.actual, it.expected, it.operator]));
  attempt('unknown', () => tracker.getCalls((() => {}) as Any));
  attempt('count', () => tracker.calls(0.5));
}

function functions(): void {
  const old = util.deprecate(function old(this: Any, a: number) { return [this, a]; }, 'old is old', 'DEP_MINE');
  console.log(old.call(1, 2), old.call(1, 3), old.length, old.name);
  attempt('deprecate', () => util.deprecate(() => {}, 'a', 1 as Any));
  console.log(JSON.stringify(util.stripVTControlCharacters('\u001B[4mvalue\u001B[0m \u001b]8;;http://a\u0007link')));
  attempt('strip', () => util.stripVTControlCharacters(1 as Any));
  attempt('inherits', () => util.inherits(function () {}, 1 as Any));
  attempt('promisify', () => util.promisify(1 as Any));
  attempt('callbackify', () => util.callbackify(1 as Any));
  attempt('error name', () => util.getSystemErrorName(1));
  attempt('error message', () => (util as Any).getSystemErrorMessage(-2));
  const type = new util.MIMEType('Text/HTML; Charset=utf-8;a="b\\"c" ;x');
  type.params.set('z', 'q r');
  type.params.delete('charset');
  type.subtype = 'plain';
  console.log(String(type), type.essence, [...type.params], type.params.get('nothing'), JSON.stringify(type));
  attempt('mime', () => new util.MIMEType('text'));
  attempt('mime type', () => { type.type = ''; });
  attempt('mime parameter', () => type.params.set('é', 'x'));
  const parse = (args: string[], more: Any = {}) => util.parseArgs({ args, options: { a: { type: 'boolean', short: 'a' }, b: { type: 'string', short: 'b', multiple: true } }, ...more }) as Any;
  attempt('args', () => inspect(parse(['-ab', '1', '--b=2', '--', '-x'], { allowPositionals: true, tokens: true }), { depth: 4 }));
  attempt('unknown', () => parse(['--c']));
  attempt('unknown short', () => parse(['-ac']));
  attempt('positional', () => parse(['x']));
  attempt('value missing', () => parse(['--b']));
  attempt('value like an option', () => parse(['--b', '-a']));
  attempt('value unwanted', () => parse(['--a=1']));
  attempt('negative', () => parse(['--no-a'], { allowNegative: true }));
  attempt('not strict', () => inspect(parse(['--c=1', '-d', 'x'], { strict: false })));
  attempt('option type', () => util.parseArgs({ args: [], options: { a: { type: 'number' as Any } } }));
  attempt('short', () => util.parseArgs({ args: [], options: { a: { type: 'string', short: 'ab' } } }));
  attempt('style', () => util.styleText('nope' as Any, 'a'));
}

async function timers(): Promise<void> {
  console.log(await after(1, 'a'), await immediately('b'));
  const controller = new AbortController();
  const waiting = after(1000, 'never', { signal: controller.signal });
  controller.abort('why');
  await waiting.catch((error) => console.log(error.name, error.code, error.message, error.cause));
  await after(1, 'x', { signal: controller.signal }).catch((error) => console.log(error.name, error.cause));
  await (after as Any)('x').catch((error: Any) => console.log(error.code, error.message));
  await after(1, 'x', { ref: 1 as Any }).catch((error) => console.log(error.code, error.message));
  let count = 0;
  for await (const value of every(1, 'tick')) {
    console.log(value);
    if (++count === 3) break;
  }
}

export async function main(): Promise<void> {
  process.on('warning', (warning: Any) => console.log(warning.name, warning.code, warning.message));
  equality();
  failures();
  await rejections();
  tracking();
  functions();
  await timers();
}
