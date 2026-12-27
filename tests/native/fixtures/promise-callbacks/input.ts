// The order of jobs that `then`, `catch`, `finally` and the functions that combine promises take, and what
// their callbacks see.
const log: string[] = [];
const say = (it: string) => void log.push(it);
async function f(x: number) { await null; return x; }
async function bad(x: string): Promise<number> { await null; throw new Error(x); }
/** Counts jobs besides what runs. */
async function ticks(name: string, make: () => Promise<unknown>) {
  let done = false;
  const it = make().then((v) => { done = true; say(`${name} = ${JSON.stringify(v)}`); }, (e) => { done = true; say(`${name} ! ${e?.message ?? e} ${e instanceof AggregateError ? e.errors.map((it: any) => it?.message ?? it) : ''}`); });
  for (let i = 0; i < 20 && !done; i++) { say(`${name} ${i}`); await null; }
  await it;
}
const object = { get then() { say('read then'); return undefined; }, a: 1 };
const never = new Promise(() => {});
const cases: [string, () => Promise<unknown>][] = [
  ['fin', () => Promise.resolve(1).finally(() => say('run'))],
  ['fin value', () => Promise.resolve(1).finally(() => 5)],
  ['fin object', () => Promise.resolve({ a: 1 }).finally(() => {})],
  ['fin then', () => Promise.resolve(object).finally(() => {})],
  ['fin rejected', () => bad('no').finally(() => {})],
  ['fin rejected object', () => Promise.reject({ message: 'o' }).finally(() => {})],
  ['fin throws', () => f(1).finally(() => { throw new Error('thrown'); })],
  ['fin promise', () => f(1).finally(() => f(2))],
  ['fin rejecting', () => f(1).finally(() => bad('inner'))],
  ['fin thenable', () => f(1).finally(() => ({ then(r: any) { say('called'); r(9); } }))],
  ['fin plain', () => f(1).finally(() => ({ a: 1 }))],
  ['fin nothing', () => f(1).finally(undefined)],
  ['catch', () => bad('caught').catch((e) => e.message)],
  ['catch ok', () => f(3).catch(() => 0)],
  ['settled', () => Promise.allSettled([f(1), bad('x'), 3, object])],
  ['settled none', () => Promise.allSettled([])],
  ['any', () => Promise.any([bad('x'), f(2), f(3)])],
  ['any none', () => Promise.any([])],
  ['any bad', () => Promise.any([bad('x'), Promise.reject(new Error('y'))])],
  ['race', () => Promise.race([f(1), 2, bad('x')])],
  ['race bad', () => Promise.race([never, bad('x'), f(1)])],
  ['race then', () => Promise.race([Promise.resolve(object), f(1)])],
  ['set', () => Promise.race(new Set([f(1), f(2)]))],
  ['holes', () => Promise.allSettled([, f(1)])],
];

class Mine<T> extends Promise<T> {
  static made = 0;
  constructor(executor: ConstructorParameters<typeof Promise<T>>[0]) {
    super(executor);
    Mine.made++;
  }
}

/** What callbacks capture and change, and where their functions go on. */
async function captures(items: string[]) {
  let total = 0;
  const seen: unknown[] = [];
  for (const item of items) {
    await f(item.length).then((length) => {
      total += length;
      seen.push(item, () => length);
    });
  }
  const nested = await f(1).then((one) => f(2).then((two) => [one, two, total]));
  const thrown = await f(1).then((): number => { throw new TypeError('in then'); }).catch((error: Error) => error.name);
  const sloppy = await f(1).then(function (this: unknown, it) { return [typeof this, it, arguments.length]; });
  const named = await f(1).then(function own(it): number { return it > 3 ? it : own(it + 1); });
  const defaulted = await f(undefined as unknown as number).then((it = 7, ...rest) => [it, rest.length]);
  console.log(total, seen.length, nested, thrown, sloppy, named, defaulted);
}

/** Objects of the program's own with such methods, which see the functions. */
function others() {
  const own = {
    then(it: (value: number) => number) { return [it.name, it.length, it(2)]; },
    catch(it: () => string) { return [typeof it, it()]; },
    finally(it: () => void) { return it; },
  };
  console.log(own.then((value) => value * 2), own.catch(() => 'caught'), typeof own.finally(() => {}));
  const patched = Promise.resolve(3);
  patched.then = ((it?: (value: number) => number, other?: unknown) => [it?.(40), typeof other]) as never;
  console.log(patched.then((value) => value + 2), patched.catch(() => 1));
  try {
    (undefined as unknown as Promise<number>).then((it) => it);
  } catch (error) {
    console.log((error as Error).name);
  }
}

export async function main() {
  for (const [name, make] of cases) await ticks(name, make);
  // All at once: the order between them.
  await Promise.all(cases.map(([name, make]) => ticks(`all ${name}`, make)));
  console.log(log.join('\n'));
  console.log(await Promise.allSettled([f(1), bad('shown')]).then((it) => it.map((i) => Object.keys(i))));
  console.log(await Mine.race([f(1)]), await Mine.resolve(4).finally(() => 1), await Mine.resolve(4).then((it) => it), Mine.made);
  await captures(['a', 'bcd']);
  others();
}
