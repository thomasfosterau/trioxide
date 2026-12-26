// Loops over entries and pairs, whose arrays aren't made where nothing can tell.

const log: unknown[] = [];

function entries(name: string, value: any): void {
  const seen: unknown[] = [];
  try {
    for (const [key, item] of Object.entries(value)) seen.push(key, item);
  } catch (error) {
    seen.push(`${error}`);
  }
  console.log(name, seen);
}

/** Tells what is asked of it. */
function* counted(count: number, make: (index: number) => any): Generator<any> {
  try {
    for (let index = 0; index < count; index++) {
      log.push(`next ${index}`);
      yield make(index);
    }
  } finally {
    log.push('closed');
  }
}

function told(name: string, run: () => unknown): void {
  let result: unknown;
  try {
    result = run();
  } catch (error) {
    result = `${error}`;
  }
  console.log(name, result, log.splice(0));
}

class Point {
  x = 1;
  y = 2;
  get sum(): number {
    return this.x + this.y;
  }
}

function objects(): void {
  const symbol = Symbol('hidden');
  entries('plain', { a: 1, b: 'two', c: [3] });
  entries('numbers first', { b: 1, 2: 'x', 1: 'y' });
  entries('symbols', { a: 1, [symbol]: 2 });
  entries('empty', {});
  entries('array', ['x', , 'z']);
  entries('text', 'hé');
  entries('number', 5);
  entries('null', null);
  entries('undefined', undefined);
  entries('instance', new Point());
  entries('map', new Map([[1, 2]]));
  const hidden = { a: 1, b: 2, c: 3 };
  Object.defineProperty(hidden, 'b', { enumerable: false });
  entries('hidden', hidden);
  const getter = { a: 1, get b() { delete (this as any).c; return 2; }, c: 3 };
  entries('getter that deletes', getter);
  entries('proxy', new Proxy({ a: 1, b: 2 }, {
    ownKeys(target) { log.push('ownKeys'); return Reflect.ownKeys(target); },
    get(target, key) { log.push(key); return (target as any)[key]; },
  }));
  console.log(log.splice(0));
  // What was there when the loop started.
  const changing: Record<string, number> = { a: 1, b: 2, c: 3 };
  for (const [key, value] of Object.entries(changing)) {
    delete changing.b;
    changing.c = 30;
    changing[`${key}${key}`] = 0;
    log.push(`${key}=${value}`);
  }
  console.log(log.splice(0), changing);
  // Elements that are assigned, left out, or kept by functions.
  const functions: (() => string)[] = [];
  for (let [key, value] of Object.entries({ p: 1, q: 2 })) {
    functions.push(() => `${key}${value}`);
    value++;
  }
  for (const [, value] of Object.entries({ p: 1, q: 2 })) log.push(value);
  for (const [key] of Object.entries({ p: 1, q: 2 })) log.push(key);
  for (const [key, value, third] of Object.entries({ p: 1 }) as any) log.push(key, value, third);
  for (const [key, value = 'none'] of Object.entries({ p: undefined })) log.push(key, value);
  for (const pair of Object.entries({ p: 1, q: 2 })) log.push(pair.length, Array.isArray(pair));
  console.log(functions.map((it) => it()), log.splice(0));
}

function collections(): void {
  const map = new Map<any, any>([['a', 1], ['b', 2], ['c', 3]]);
  for (const [key, value] of map) {
    if (key === 'a') {
      map.delete('b');
      map.set('d', 4);
    }
    log.push(key, value);
  }
  for (const [key, value] of map.entries()) log.push(key, value);
  for (const [key] of map) log.push(key);
  for (const [first, second] of new Set(['x', 'y']).entries()) log.push(first, second);
  for (const [first, second] of new Set(['xy', 'z'])) log.push(first, second);
  for (const value of map.values()) log.push(value);
  for (const key of map.keys()) log.push(key);
  for (const entry of map) log.push(entry.length);
  console.log(log.splice(0));
  // An iterator that is left and gone on with.
  const left = map.entries();
  for (const [key] of left) {
    log.push(key);
    break;
  }
  console.log(left, log.splice(0));
  console.log(left.next(), [...left], left.next(), left);
  const values = map.values();
  values.next();
  console.log(values, Array.from(values), values);
  outer: for (const [key] of map) {
    for (const [other] of map) {
      if (other === 'c') continue outer;
      log.push(key + other);
    }
  }
  console.log(log.splice(0));
}

function iterables(): void {
  const pair = (index: number): any => [index, index * 2];
  told('arrays', () => { const seen = []; for (const [a, b] of [[1, 2], [3], [], [5, 6, 7]]) seen.push(a, b); return seen; });
  told('generator', () => { let sum = 0; for (const [a, b] of counted(3, pair)) sum += a + b; return sum; });
  told('left by break', () => { for (const [a] of counted(3, pair)) if (a === 1) break; });
  told('left by return', () => { for (const [a, b] of counted(3, pair)) if (a === 1) return b; return 0; });
  told('left by an error', () => { for (const [a, b] of counted(3, pair)) if (a === 1) throw new Error(`at ${b}`); });
  told('not iterable', () => { for (const [a, b] of counted(3, (index) => index)) log.push(a, b); });
  told('null inside', () => { for (const [a, b] of counted(3, () => null)) log.push(a, b); });
  told('one of each', () => { for (const [a] of counted(2, () => counted(5, (it) => it))) log.push(a); });
  told('two of each', () => { for (const [a, b] of counted(2, () => counted(1, (it) => it))) log.push(a, b); });
  told('getter', () => {
    const entry: any = [1, 2];
    Object.defineProperty(entry, 1, { get() { throw new Error('read'); } });
    for (const [a, b] of counted(2, () => entry)) log.push(a, b);
  });
  told('nothing', () => { for (const [a, b] of undefined as any) log.push(a, b); });
  const own: any = { next: () => (own.done = !own.done, { done: !own.done, value: 'ab' }), [Symbol.iterator]: () => own, return() { log.push('return'); return {}; } };
  told('own iterator', () => { for (const [a, b] of own) log.push(a, b); });
}

/** An entry of a `Map` is an array for whoever changed what those give. */
function iterators(): void {
  const map = new Map([['a', 1], ['b', 2]]);
  const iterator: any = map.entries();
  iterator.next = () => ({ done: true });
  for (const [key] of iterator) log.push(key);
  const closing: any = map.entries();
  closing.return = () => { log.push('return'); return {}; };
  for (const [key] of closing) { log.push(key); break; }
  console.log(log.splice(0));
}

export function main(): void {
  objects();
  collections();
  iterables();
  iterators();
}
