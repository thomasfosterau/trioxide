// The order in which calls evaluate their parts, and tests of types and literals.

declare const added: any;

export function main() {
  const log: string[] = [];
  const note = <T>(name: string, value: T): T => {
    log.push(name);
    return value;
  };
  const flush = () => console.log(log.splice(0).join(' '));

  // The function is read before the arguments are evaluated, and checked after.
  const counter = {
    count: 0,
    get add() {
      log.push('get');
      return function (this: { count: number }, ...values: number[]) {
        for (const value of values) this.count += value;
        return this.count;
      };
    },
    missing: undefined as any,
  };
  const missing = ['missing'][0]!;
  console.log(counter.add(note('a', 1), ...note('b', [2, 3])));
  flush();
  console.log(counter[note('key', 'add')](note('c', 4)));
  flush();
  for (const call of [
    () => counter.missing(note('evaluated', 1)),
    () => (counter as any)[missing](note('evaluated', 1)),
    () => counter.missing.deeper(note('skipped', 1)),
    () => (counter as any).count(),
  ]) {
    try {
      call();
    } catch (error) {
      console.log((error as Error).message);
    }
    flush();
  }

  // An argument may replace the receiver, the method or a variable passed before it.
  let target: any = { name: 'first', show(...rest: unknown[]) { return [this.name, ...rest].join(); } };
  console.log(target.show((target = { name: 'second' }).name));
  const replaced: any = { run: (value: unknown) => `old ${value}` };
  console.log(replaced.run((replaced.run = () => 'new', 1)), replaced.run());
  let passed: any = 'before';
  const both = (left: unknown, right: unknown) => `${left} ${right}`;
  console.log(both(passed, (passed = 'after')));
  const reads = (...values: unknown[]) => values.map(String).join();
  console.log(reads(passed), 'text'.concat(passed), [3, 1, 2].includes(passed));

  // Primitive receivers.
  console.log('abc'.at(-1), (255).toString(16), true.toString(), 10n.toString(2), Symbol('s').toString());
  for (const nullish of [null, undefined] as any[]) {
    try {
      nullish.method(note('skipped', 1));
    } catch (error) {
      console.log((error as Error).message);
    }
  }
  flush();

  // Globals can be added, replaced and removed.
  const world = globalThis as any;
  const read = () => {
    try {
      return current();
    } catch (error) {
      return (error as Error).message;
    }
  };

  const current = () => added;
  console.log(read(), typeof added);
  world.added = 1;
  console.log(read(), typeof added);
  world.added = 'two';
  console.log(read(), typeof added);
  Object.defineProperty(world, 'added', { get: () => 'from a getter', configurable: true });
  console.log(read());
  delete world.added;
  console.log(read(), typeof added);
  (Object.prototype as any).added = 'inherited';
  console.log(read(), typeof added);
  delete (Object.prototype as any).added;
  console.log(read());

  // typeof against each literal, and one that is no type.
  const kinds: any[] = [
    undefined, null, true, 1, 'text', Symbol.iterator, 1n, {}, [], () => 1, class {},
    new Proxy({}, {}), new Proxy(() => 1, {}), /x/, Object(1),
  ];
  for (const kind of kinds) {
    console.log(
      [
        typeof kind === 'undefined', typeof kind === 'object', typeof kind === 'boolean',
        typeof kind == 'number', typeof kind === 'string', typeof kind === 'symbol',
        typeof kind === 'bigint', typeof kind === 'function', (typeof kind as string) === 'other',
        typeof kind !== 'function', typeof kind != 'object',
      ].map(Number).join(''),
      [kind === null, kind !== null, kind === undefined, kind == null, kind != undefined].map(Number).join(''),
    );
  }

  // Strings of both widths, joined ones too, against literals.
  const wide = '\u2026start'.slice(1);
  const joined = ['st', 'art'].reduce((left, right) => left + right);
  for (const text of ['start', wide, joined, 'star', 'starT', '', new String('start'), 5] as any[]) {
    console.log(text === 'start', 'start' === text, text !== 'start', text == 'start', text === '', text === '\u2026');
  }
  console.log(wide.startsWith('st'), wide.endsWith('rt'), 'a\u2026b'.indexOf('b'), 'start'.lastIndexOf(wide));

  // ToInt32 and ToUint32.
  const numbers = [
    0, -0, 1.9, -1.9, 2 ** 31, -(2 ** 31), 2 ** 32, 2 ** 32 + 5, -(2 ** 32) - 5, 2 ** 53 + 2, -(2 ** 53) - 2,
    2 ** 63, -(2 ** 63), 2 ** 63 - 1024, 2 ** 64 + 2 ** 13, -(2 ** 64) - 2 ** 13, 1e300, 5e-324, NaN, Infinity, -Infinity,
  ];
  for (const number of numbers) console.log(number | 0, number >>> 0, ~number, number << 3, number >> 1, 1 << number);

  // Integers stay integers from one bitwise operation to the next.
  const mix = (hash: number, word: number) => {
    const scrambled = Math.imul(Math.imul(word, 0xcc9e2d51) << 15 | word >>> 17, 0x1b873593);
    return (Math.imul((hash ^ scrambled) >>> 0, 5) + 0xe6546b64) | 0;
  };
  let hash = 0;
  for (const number of numbers) {
    hash = mix(hash, number);
    const large = number | 2 ** 40;
    console.log(
      hash, ~~number, ~(number >>> 0), (number >>> 0) >> 1, (number | 0) >>> 1, large & 0xffffffff, number ^ 1e10,
      (number >>> 0) % 7, (number | 0) / 2, -(number | 0), Math.clz32(number >>> 3), Math.clz32(number | 0), 1 << 33,
      5 >>> 32, (number & 0) * -1, Math.imul(number >>> 0, 3), Math.imul(hash, Number('0x10')), number >> (number >>> 1),
    );
  }

  // Elements of typed arrays, in and out of range.
  const bytes = new Uint8Array(4);
  const view = new DataView(bytes.buffer);
  for (const number of numbers) {
    bytes[1] = number;
    view.setInt16(2, number, true);
    console.log(bytes[1], view.getInt16(2, true), view.getInt16(2), view.getUint32(0));
  }
  bytes[9] = 1;
  console.log(bytes[9], bytes[-1 as any], new Float64Array([1.5])[0], new BigInt64Array([-5n])[0], new Uint8ClampedArray([300, -5, 1.5])[0]);
}
