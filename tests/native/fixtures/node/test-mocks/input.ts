// The mocks of node:test, its reporters and what it exports.

import fs from 'node:fs';
import nodeTest, * as exported from 'node:test';
import { assert as assertions, mock, snapshot } from 'node:test';
import * as reporters from 'node:test/reporters';
import { Readable } from 'node:stream';
import timers from 'node:timers';
import timersPromises from 'node:timers/promises';

const failed = (name: string, run: () => unknown): void => {
  try {
    console.log(name, run());
  } catch (error) {
    const { code, message } = error as { code?: string; message: string };
    console.log(name, code, message);
  }
};
type Call = { arguments: unknown[]; error?: unknown; result?: unknown; target?: unknown; this?: unknown };
const show = (calls: readonly unknown[]): unknown[] =>
  (calls as Call[]).map(({ arguments: args, error, result }) => [args, String(error), result]);

function functions(): void {
  const add = mock.fn((a: number, b: number) => a + b);
  console.log(add(1, 2), add(3, 4), add.mock.callCount(), show(add.mock.calls), add.length);
  console.log(Object.keys(add.mock.calls[0]), (add.mock.calls[0] as Call).this, add.mock.calls[0].stack instanceof Error);
  add.mock.mockImplementation((a: number, b: number) => a * b);
  add.mock.mockImplementationOnce(() => -1);
  add.mock.mockImplementationOnce(() => -2, 4);
  console.log(add(5, 6), add(5, 6), add(5, 6), add(5, 6));
  add.mock.restore();
  add.mock.resetCalls();
  console.log(add(5, 6), add.mock.callCount());

  const twice = mock.fn(() => 'real', () => 'fake', { times: 2 });
  console.log(twice(), twice(), twice(), twice.mock.callCount());
  const empty = mock.fn();
  console.log(empty(1), show(empty.mock.calls));
  const throwing = mock.fn(() => {
    throw new RangeError('thrown');
  });
  failed('throwing', throwing);
  console.log(show(throwing.mock.calls));

  class Point {
    constructor(public x: number) {}
  }
  const Mocked = mock.fn(Point);
  const point = new Mocked(3);
  const [call] = Mocked.mock.calls as unknown as Call[];
  console.log(point instanceof Point, point, call.this === point, call.target === Point, call.result === point);

  failed('fn', () => mock.fn(5 as never));
  failed('times', () => mock.fn(() => {}, { times: 0 }));
  failed('implementation', () => add.mock.mockImplementation('x' as never));
  failed('onCall', () => add.mock.mockImplementationOnce(() => 1, 0));
}

function methods(): void {
  class Base {
    value = 2;
    double(): number {
      return this.value * 2;
    }
    get size(): number {
      return this.value;
    }
    set size(size: number) {
      this.value = size;
    }
  }
  const object = new Base();
  const spy = mock.method(object, 'double');
  console.log(object.double(), spy.mock.callCount(), Object.hasOwn(object, 'double'));
  spy.mock.mockImplementation(function (this: Base) {
    return this.value * 10;
  });
  console.log(object.double(), (spy.mock.calls[1] as Call).this === object);
  spy.mock.restore();
  console.log(object.double());

  const getter = mock.getter(object, 'size', () => 99);
  console.log(object.size, getter.mock.callCount());
  getter.mock.restore();
  const setter = mock.method(object, 'size', { setter: true });
  object.size = 7;
  console.log(object.value, show(setter.mock.calls));
  mock.restoreAll();

  const read = mock.method(fs, 'readFileSync', () => 'not a file');
  console.log(fs.readFileSync('/nowhere'), read.mock.callCount());
  mock.reset();
  failed('restored', () => fs.readFileSync('/nowhere'));

  failed('missing', () => mock.method(object, 'missing' as never));
  failed('name', () => mock.method(object, 5 as never));
  failed('both', () => mock.method(object, 'size' as never, { getter: true, setter: true } as never));
  failed('not a getter', () => mock.getter(object, 'size', { getter: false } as never));
  failed('object', () => mock.method(null as never, 'x' as never));
}

function properties(): void {
  type Properties = { property: (object: object, name: string, ...values: unknown[]) => { mock: PropertyMock } };
  type PropertyMock = {
    accesses: { type: string; value: unknown }[];
    accessCount(): number;
    mockImplementation(value: unknown): void;
    mockImplementationOnce(value: unknown, on?: number): void;
    resetAccesses(): void;
    restore(): void;
  };
  const tracker = mock as unknown as Properties;
  const object = { a: 1, b: 2 };
  const own = tracker.property(object, 'a', 10);
  console.log(object.a, own.mock.accessCount());
  object.a = 11;
  own.mock.mockImplementationOnce(12);
  console.log(object.a, object.a, own.mock.accesses.map(({ type, value }) => [type, value]));
  own.mock.resetAccesses();
  own.mock.restore();
  console.log(object, own.mock.accessCount());
  failed('missing property', () => tracker.property(object, 'c'));
}

async function time(): Promise<void> {
  const log: unknown[] = [];
  const real = { setTimeout, Date };
  mock.timers.enable({ now: 1000 });
  setTimeout((...args: unknown[]) => log.push(['timeout', Date.now(), ...args]), 50, 'a', 'b');
  const interval = setInterval(() => log.push(['interval', Date.now()]), 20);
  setImmediate(() => log.push('immediate'));
  timers.setTimeout(() => log.push('from the module'), 30);
  const cleared = setTimeout(() => log.push('cleared'), 5);
  clearTimeout(cleared);
  mock.timers.tick(0);
  console.log(log.splice(0), Date.now(), new Date().toISOString(), typeof Date(), new Date(5).getTime());
  console.log(new Date(2020, 1, 2, 3, 4, 5, 6).getTime() === new real.Date(2020, 1, 2, 3, 4, 5, 6).getTime());
  mock.timers.tick(45);
  console.log(log.splice(0));
  mock.timers.tick(10);
  clearInterval(interval);
  mock.timers.tick(100);
  console.log(log.splice(0), new Date() instanceof Date, Date.name, Date.length, String(Date));
  setTimeout(() => log.push('last'), 500);
  mock.timers.runAll();
  console.log(log.splice(0), Date.now());
  mock.timers.setTime(5000);
  console.log(Date.now());

  const waited = timersPromises.setTimeout(100, 'value');
  mock.timers.tick(100);
  console.log(await waited);
  const controller = new AbortController();
  const aborted = timersPromises.setTimeout(100, 'value', { signal: controller.signal });
  controller.abort('reason');
  console.log(await aborted.catch((error: Error) => [error.name, error.cause]));
  const immediate = timersPromises.setImmediate('now');
  mock.timers.tick(0);
  console.log(await immediate);
  const scheduled = timersPromises.scheduler.wait(10);
  mock.timers.tick(10);
  console.log(await scheduled);
  const ticks = timersPromises.setInterval(10, 'tick');
  const first = ticks.next();
  mock.timers.tick(30);
  console.log(await first, await ticks.next(), await ticks.next(), await ticks.return?.(undefined));

  failed('again', () => mock.timers.enable());
  mock.timers.reset();
  console.log(setTimeout === real.setTimeout, Date === real.Date);
  failed('tick', () => mock.timers.tick());
  failed('api', () => mock.timers.enable({ apis: ['queueMicrotask' as never] }));
  mock.timers.enable({ apis: ['Date'], now: new Date(7) });
  console.log(Date.now(), setTimeout === real.setTimeout);
  failed('negative', () => mock.timers.tick(-1));
  mock.timers[Symbol.dispose]();
}

async function reports(): Promise<void> {
  const error = Object.assign(new Error('failed'), { failureType: 'testCodeFailure', code: 'E_OWN' });
  const events = [
    { type: 'test:start', data: { nesting: 0, name: 'outer <&"' } },
    { type: 'test:start', data: { nesting: 1, name: 'inner' } },
    { type: 'test:pass', data: { nesting: 1, name: 'inner', testNumber: 1, details: { duration_ms: 1.5 }, skip: 'why' } },
    { type: 'test:plan', data: { nesting: 1, count: 1 } },
    { type: 'test:diagnostic', data: { nesting: 1, message: 'told -- it', level: 'warn' } },
    { type: 'test:fail', data: { nesting: 0, name: 'outer <&"', testNumber: 1, details: { duration_ms: 2, error: error.message } } },
    { type: 'test:stdout', data: { message: 'printed\n\n# this' } },
    {
      type: 'test:coverage',
      data: {
        nesting: 0,
        summary: {
          workingDirectory: '/a',
          totals: { coveredLinePercent: 50, coveredBranchPercent: 50, coveredFunctionPercent: 50 },
          files: [
            {
              path: '/a/b.js',
              functions: [{ name: 'f', count: 2, line: 1 }, { name: '', count: 0, line: 3 }],
              branches: [{ line: 1, count: 2 }],
              lines: [{ line: 2, count: 0 }, { line: 1, count: 2 }],
              totalFunctionCount: 2,
              coveredFunctionCount: 1,
              totalBranchCount: 1,
              coveredBranchCount: 1,
              totalLineCount: 2,
              coveredLineCount: 1,
              coveredLinePercent: 50,
              coveredBranchPercent: 100,
              coveredFunctionPercent: 50,
            },
          ],
        },
      },
    },
  ];
  type Reporter = (source: unknown) => AsyncIterable<string>;
  const { dot, junit, lcov, spec, tap } = reporters as unknown as Record<string, Reporter> & {
    lcov: NodeJS.ReadWriteStream;
    spec: new () => NodeJS.ReadWriteStream;
  };
  const uncovered = events.slice(0, -1);
  for (const reporter of [dot, junit, tap]) {
    let text = '';
    for await (const part of reporter(Readable.from(uncovered))) text += part;
    console.log(text.replace(/hostname="[^"]*"/, ''));
  }
  for (const [reporter, source] of [[new spec(), uncovered], [lcov, events]] as const) {
    let text = '';
    for await (const part of Readable.from(source).pipe(reporter)) text += part;
    console.log(text);
  }
}

export async function main(): Promise<void> {
  console.log(Object.keys(exported).sort());
  console.log(Object.keys(nodeTest), Object.keys(nodeTest.skip), nodeTest === nodeTest.test, nodeTest.it === nodeTest);
  console.log(Object.keys(snapshot), Object.keys(assertions), Object.keys(reporters).sort());
  failed('register', () => assertions.register(5 as never, () => {}));
  failed('serializers', () => snapshot.setDefaultSnapshotSerializers([5 as never]));
  functions();
  methods();
  properties();
  await time();
  await reports();
}
