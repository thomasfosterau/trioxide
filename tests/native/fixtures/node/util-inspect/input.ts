import { format, formatWithOptions, inspect } from 'node:util';

class Point {
  x = 1;
  #y = 2;
  get sum() {
    return this.x + this.#y;
  }
}

const mixed = {
  zeta: [1, 'two', null, undefined, true, 3n, Symbol('s')],
  alpha: { date: new Date(0), pattern: /a+/gi, call: function named() {}, map: new Map([['k', { v: 1 }]]) },
  get both() {
    return 'got';
  },
  set both(_value) {},
  get only() {
    return { nested: [1] };
  },
  get fails(): never {
    throw new Error('no');
  },
  'needs quotes': new Set([1]),
  [Symbol('key')]: -0,
};

export function main(): void {
  for (const options of [
    { colors: true },
    { sorted: true },
    { sorted: (a: string, b: string) => (a < b ? 1 : -1) },
    { getters: true },
    { getters: 'get' as const },
    { getters: 'set' as const },
    { compact: false },
    { compact: true },
    { compact: 1 },
    { compact: true, breakLength: 40 },
    { compact: false, colors: true, depth: 0 },
    { breakLength: Infinity },
    { showHidden: true },
  ]) {
    console.log(inspect(mixed, options));
  }
  const circular: Record<string, unknown> = { name: 'loop', list: [] };
  circular.self = circular;
  (circular.list as unknown[]).push(circular);
  console.log(inspect(circular, { compact: true }), inspect(circular, { colors: true }));

  const proxy = new Proxy({ target: 1 }, { get: () => 2 });
  console.log(inspect(proxy), inspect(proxy, { showProxy: true }), inspect([proxy], { showProxy: true, depth: 0 }));
  console.log(inspect('x'.repeat(30), { maxStringLength: 10 }), inspect(['abc'], { maxStringLength: 2 }));
  console.log(inspect('x'.repeat(30), { maxStringLength: null }), inspect([1, 2, 3, 4], { maxArrayLength: 2 }));
  console.log(inspect([123456.789012, -1234567, 1234567890123n, 1e21, 0.1234], { numericSeparator: true }));
  console.log(inspect(new Uint8Array([1, 2]), { showHidden: true }), inspect([1, , 3], { showHidden: true }));
  console.log(inspect(new Point(), { showHidden: true }), inspect(new Point(), true, null, true));
  console.log(inspect(Array.from({ length: 30 }, (_, i) => i * 7), { colors: true }));
  console.log(inspect([new Error('x').name, Object(1), Object('s'), [, 1]], { colors: true }));
  console.log(inspect(Promise.resolve(1), { colors: true }), inspect(new WeakMap(), { colors: true }));
  console.log(inspect(new ArrayBuffer(2), { colors: true }));

  class Shown {
    [inspect.custom](depth: number, options: Record<string, unknown>, own: unknown) {
      const { stylize, ...rest } = options as { stylize: (text: string, style: string) => string };
      return `${stylize('styled', 'number')} ${depth} ${own === inspect} ${JSON.stringify(rest)}`;
    }
  }
  console.log(inspect(new Shown(), { colors: true, extra: 1 } as never));
  console.log(inspect(new Shown(), { customInspect: false }));

  console.log(formatWithOptions({ colors: true }, '%s %O %o', 'a', { b: 1 }, [1]), { c: 1 });
  console.log(formatWithOptions({ compact: false }, 'x', { a: 1, b: [2] }));
  console.log(format('%j %d %i', circular, 12n, 4.7), format('%s', { toString: () => 'own' }));

  inspect.defaultOptions.depth = 0;
  console.log(inspect({ a: { b: 1 } }));
  console.log({ a: { b: 1 } });
  inspect.defaultOptions = { depth: 2, compact: 1 };
  console.log(inspect({ a: { b: 1 } }), inspect.defaultOptions);
  inspect.defaultOptions = { compact: 3 };
}
