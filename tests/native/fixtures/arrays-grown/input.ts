// Elements added by index, entries taken apart, and `for…in` over objects with many keys.

function fill(it: any, from: number, to: number) {
  for (let i = from; i < to; i++) it[i] = i * 2;
  return it;
}

function attempt(change: () => unknown) {
  try {
    console.log(change());
  } catch (error) {
    console.log((error as Error).message);
  }
}

function add() {
  console.log(fill([], 0, 5), fill([1, , 3], 1, 2), fill([], 3, 5), fill({}, 0, 2), fill(new Uint8Array(2), 0, 4));
  const far = fill([1], 5000, 5001);
  console.log(far.length, far[5000], far[4999], Object.keys(far));
  class Stack extends Array {
    get top() {
      return this[this.length - 1];
    }
  }
  const stack = fill(new Stack(), 0, 4);
  console.log(stack.top, stack.length, stack);
  attempt(() => fill(Object.freeze([1]), 0, 2));
  attempt(() => fill(Object.freeze([1]), 1, 2));
  attempt(() => fill(Object.preventExtensions([1]), 1, 2));
  attempt(() => fill(Object.defineProperty([1], 'length', { writable: false }), 1, 2));
  attempt(() => fill(Object.defineProperty([1], 0, { writable: false }), 0, 2));
  const log: unknown[] = [];
  const base = Object.defineProperty([], 1, { set: (it) => log.push(it), get: () => 'inherited' });
  const heir = Object.setPrototypeOf([0], base);
  fill(heir, 1, 3);
  console.log(log, heir.length, Object.keys(heir), heir[1]);
  const fixed = Object.setPrototypeOf([], Object.freeze(['fixed']));
  attempt(() => fill(fixed, 0, 1));
  const proxied = Object.setPrototypeOf([], new Proxy([], { set: (_, key, value) => log.push(key, value) > 0 }));
  fill(proxied, 0, 1);
  console.log(log, proxied.length);
  const names: any = [];
  for (const name of ['0', '1', '01', '-1', '1.5', '4294967295']) names[name as any] = name;
  names[-0] = 'zero';
  names[2.5] = 'half';
  console.log(names.length, names);
  const grid: any = [];
  for (let y = 0; y < 3; y++) {
    grid[y] = [];
    for (let x = 0; x < 3; x++) grid[y][x] = x * y;
  }
  console.log(JSON.stringify(grid));
}

function entries() {
  const list: any = ['a', , 'c'];
  for (const [index, value] of list.entries()) {
    console.log(index, value);
    if (list.length < 5) list.push('more' + index);
  }
  for (const [index] of list.entries()) if (index > 1) break;
  for (const [, value, third] of list.entries()) console.log(value, third);
  for (const [index, ...rest] of list.entries()) console.log(index, rest);
  for (const entry of list.entries()) console.log(entry);
  for (const [index, value] of new Uint8Array([7, 8]).entries()) console.log(index, value);
  for (const [index, value] of Array.prototype.entries.call({ length: 2, 1: 'one' })) console.log(index, value);
  const iterator = list.entries();
  console.log(iterator.next(), [...iterator].length, iterator.next(), iterator.next());
  for (const [index] of iterator) console.log('never', index);
  const twice = ['x', 'y', 'z'].entries();
  for (const [index] of twice) if (index === 0) break;
  for (const [index, value] of twice) console.log(index, value);
  const broken = Object.defineProperty([1, 2, 3], 1, { get() { throw new Error('broken'); } }).entries();
  attempt(() => {
    for (const [index, value] of broken) console.log(index, value);
  });
  console.log(new Map(list.entries()), Object.fromEntries(['p', 'q'].entries()), Array.from([1].entries()));
  console.log(iterator[Symbol.toStringTag], iterator[Symbol.iterator]() === iterator);
}

function keys() {
  const make = () => Object.fromEntries(Array.from({ length: 80 }, (_, i) => ['key' + i, i])) as any;
  const visit = (it: any, change?: (key: string, it: any) => void) => {
    const seen: string[] = [];
    for (const key in it) {
      seen.push(key);
      change?.(key, it);
    }
    console.log(seen.length, seen.slice(0, 3).join(), seen.slice(-3).join());
  };
  visit(make());
  visit(make(), (key, it) => { it[key] = 0; });
  visit(make(), (key, it) => { delete it[key]; });
  visit(make(), (key, it) => { if (key === 'key3') delete it.key79; });
  visit(make(), (key, it) => { if (key === 'key3') { delete it.key79; it.key79 = 'again'; } });
  visit(make(), (key, it) => { it['new' + key] = 1; });
  visit(Object.assign(make(), { 5: 'five', 1: 'one', [Symbol('no')]: 1 }));
  visit(Object.defineProperty(make(), 'hidden', { value: 1 }));
  visit(Object.assign(Object.create({ below: 1, key3: 'shadowed' }), make()));
  visit(make(), (key, it) => { if (key === 'key3') Object.setPrototypeOf(it, { late: 1 }); });
}

export function main() {
  add();
  entries();
  keys();
}
