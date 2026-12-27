// Loops over a Map or Set call what a program put in the place of the usual iterators.

const map: any = new Map<string, number>([['a', 1], ['b', 2]]);
const set: any = new Set<string>(['x', 'y']);
const show = (label: string) => {
  const seen: unknown[] = [];
  for (const [key, value] of map) seen.push(key, value);
  for (const value of set) seen.push(value);
  console.log(label, seen.join(), [...map].length, Array.from(set).join(), new Map(map).size);
};

/** Runs `check` while `object[key]` is something else. */
function during(object: any, key: PropertyKey, value: PropertyDescriptor, check: () => void): void {
  const before = Object.getOwnPropertyDescriptor(object, key);
  Object.defineProperty(object, key, { configurable: true, ...value });
  try {
    check();
  } finally {
    if (before) Object.defineProperty(object, key, before);
    else delete object[key];
  }
}

export function main(): void {
  show('usual');
  // An object's own method, and that of a class.
  during(map, Symbol.iterator, { value: function* () { yield ['own', 0]; } }, () => show('own'));
  class Reversed extends Map<string, number> {
    override *[Symbol.iterator](): any {
      yield* [...super.entries()].reverse();
    }
  }
  console.log([...new Reversed(map)], [...new (class extends Set<string> {})(set)]);

  during(Map.prototype, Symbol.iterator, { value: Map.prototype.keys }, () => {
    console.log([...map], [...set]);
    for (const [first, second] of map) console.log(first, second);
  });
  during(Set.prototype, Symbol.iterator, { value: undefined }, () => {
    try {
      for (const value of set) console.log(value);
    } catch (error) {
      console.log((error as Error).name, (error as Error).message);
    }
  });

  const iterators = Object.getPrototypeOf(map[Symbol.iterator]());
  const next = iterators.next;
  let calls = 0;
  during(iterators, 'next', { value(this: any) { calls++; return next.call(this); } }, () => show('next'));
  console.log(calls);

  // Leaving a loop calls `return`, which these iterators usually don't have.
  let closed = 0;
  const closing = { value() { closed++; return {}; } };
  const leave = () => {
    for (const _ of map) break;
    for (const _ of set) break;
    const [first] = map;
    return first;
  };
  during(iterators, 'return', closing, () => console.log(leave(), closed));
  during(Object.getPrototypeOf(iterators), 'return', closing, () => console.log(leave(), closed));
  show('usual again');

  // Getters of built-in classes, replaced and removed.
  const size = () => { try { return map.size; } catch (error) { return (error as Error).message; } };
  const sizes: unknown[] = [size(), size()];
  during(Map.prototype, 'size', { get() { return 'patched'; } }, () => sizes.push(size(), size()));
  during(Map.prototype, 'size', { get: undefined, set() {} }, () => sizes.push(size(), size()));
  sizes.push(size(), size());
  map.__proto__ = Set.prototype;
  sizes.push(size());
  map.__proto__ = Map.prototype;
  sizes.push(size());
  console.log(sizes);
  const holder: any = { url: new URL('https://example.com/a?b=c') };
  for (let i = 0; i < 3; i++) console.log(holder.url.host.length, holder.url.searchParams.size);
  // One that changes where the value is while it runs.
  during(URL.prototype, 'host', { get(this: any) { holder.url = undefined; return this.pathname; } }, () => {
    console.log(holder.url.host.length, holder.url);
  });
}
