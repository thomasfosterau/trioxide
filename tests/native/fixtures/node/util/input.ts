import { callbackify, format, inherits, inspect, promisify, types } from 'node:util';
import * as util from 'util';

export async function main(): Promise<void> {
  console.log(format('%s is %d years, %i, %f, %j %o %%', 'Zoë', 41.5, 41.5, '1.5', { a: 1 }, [1]), format('a', 1, {}));
  console.log(inspect({ a: { b: { c: { d: 1 } } } }, { depth: 0 }), inspect({ a: { b: { c: { d: 1 } } } }, { depth: null }));
  class Point {
    x = 1;
    [inspect.custom](depth: number) {
      return `Point<${this.x}, ${typeof depth}>`;
    }
  }
  console.log(inspect(new Point()), new Point(), [new Point()]);
  const read = (ok: boolean, done: (error: Error | null, value?: string) => void) =>
    setImmediate(() => (ok ? done(null, 'value') : done(new Error('failed'))));
  console.log(await promisify(read)(true));
  await promisify(read)(false).catch((error) => console.log(error.message));
  await promisify(setTimeout)(1);
  await new Promise<void>((resolve) => {
    callbackify(async (n: number) => n * 2)(4, (error, value) => resolve(console.log(error, value)));
  });
  function Child() {}
  function Parent() {}
  inherits(Child as never, Parent as never);
  console.log(Object.getPrototypeOf(Child.prototype) === Parent.prototype);
  console.log(types.isPromise(Promise.resolve()), types.isDate({}), types.isRegExp(/x/));
  console.log(new util.TextDecoder().decode(new util.TextEncoder().encode('é')));
}
