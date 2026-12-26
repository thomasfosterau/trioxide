// Object literals that give away functions declared around them.

interface Node {
  value: number;
  next: Node | undefined;
}

function createStack(hooks: { changed(size: number): void }) {
  let top: Node | undefined;
  let size = 0;
  return { push, pop, peek, clear, isEmpty };

  function push(value: number): void {
    top = { value, next: top };
    hooks.changed(++size);
  }
  function pop(fallback = -1): number {
    if (top === undefined) return fallback;
    const { value } = top;
    top = top.next;
    hooks.changed(--size);
    return value;
  }
  function peek(): number | undefined {
    return top?.value;
  }
  function clear(): void {
    while (!isEmpty()) pop();
  }
  function isEmpty(): boolean {
    return top === undefined;
  }
}

const sizes: number[] = [];
const { push, pop, peek, clear, isEmpty } = createStack({
  changed(size) {
    sizes.push(size);
  },
});

function describe(it: Record<string, unknown>): unknown[] {
  return Object.entries(it).map(([key, value]) => {
    const it = value as { name: string; length: number };
    return [key, it.name, it.length, Object.hasOwn(it, "prototype")];
  });
}

function shapes() {
  function Point(this: { x: number }, x: number) {
    this.x = x;
  }
  function Empty() {}
  function count() {
    return arguments.length;
  }
  function* numbers(from: number) {
    yield from;
    yield from + 1;
  }
  async function later(value: number) {
    return value + 1;
  }
  function first([a]: number[], { b } = { b: 2 }, ...rest: number[]) {
    return a + b + rest.length;
  }
  function pair([a]: number[], { b } = { b: 2 }) {
    return [a, b].join();
  }
  function factorial(n: number): number {
    return n < 2 ? 1 : n * factorial(n - 1);
  }
  function same(same: number) {
    return same + 1;
  }
  const used = [pair([1]), same(1), count()];
  return { Point, Empty, count, numbers, later, first, pair, factorial, same, used };
}

function identities() {
  function kept() {}
  function shared() {}
  function looped() {}
  const all: { looped(): void }[] = [];
  for (let i = 0; i < 2; i++) all.push({ looped });
  let i = 0;
  const more: { again(): void }[] = [];
  function again() {}
  do more.push({ again });
  while (++i < 2);
  const make = () => ({ kept });
  const [one, two] = [{ shared }, { shared }];
  return [
    make().kept === make().kept,
    one.shared === two.shared,
    all[0]!.looped === all[1]!.looped,
    more[0]!.again === more[1]!.again,
  ];
}

export async function main(): Promise<string> {
  for (let i = 0; i < 5; i++) push(i);
  const popped = [pop(), pop(7), peek()];
  clear();
  popped.push(pop(), pop(7), peek(), Number(isEmpty()));
  const it = shapes();
  const Point = it.Point as unknown as new (x: number) => { x: number };
  const Empty = it.Empty as unknown as new () => object;
  const empty = new Empty();
  return JSON.stringify([
    popped,
    sizes,
    describe(it),
    new Point(3).x,
    [empty instanceof Empty, empty.constructor === Empty],
    (it.count as (...all: number[]) => number)(1, 2, 3),
    [...it.numbers(4)],
    await it.later(1),
    it.first([1], undefined, 1, 2),
    it.pair([5]),
    it.factorial(5),
    it.same(1),
    it.used,
    identities(),
  ]);
}
