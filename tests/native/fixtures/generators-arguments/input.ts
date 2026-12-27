// What generators yield as arguments of functions with rest parameters.
class Item {
  constructor(public name: string) {}
}

class Shelf {
  items = [new Item("a"), new Item("b")];
  *each(): Generator<Item> {
    for (const it of this.items) yield it;
  }
  names(...items: Item[]): string {
    return items.map((it) => it.name).join();
  }
  sum(first: number, ...rest: number[]): number {
    return rest.reduce((a, b) => a + b, first);
  }
}

function* count(to: number): Generator<number> {
  for (let i = 1; i <= to; i++) yield i;
  console.log("counted", to);
}

function* failing(): Generator<number> {
  yield 1;
  throw new Error("no more");
}

function all(...numbers: number[]): number {
  return numbers.length;
}

function list(...values: unknown[]): string {
  return JSON.stringify(values);
}

/** Untyped code gets the instances of this class, and could call its methods. */
class Shown {
  total = 3;
  *each(...values: number[]): Generator<number> {
    yield* values;
    yield this.total;
  }
}

function show(it: any): string[] {
  return [...it.each(7)].map((value: any) => `${value}!`);
}

export function main() {
  const shown = new Shown();
  const shelf = new Shelf();
  const results = [
    shelf.names(...shelf.each()),
    shelf.names(new Item("first"), ...shelf.each(), new Item("last")),
    shelf.sum(0, ...count(3), 10),
    all(...count(2)),
    list("x", ...count(2), ...count(1), "y"),
    Math.max(...count(4)),
    [...shown.each(...[1, 2], 5)].join(),
    show(shown).join(),
    [0].concat(...[[1], [2]]).length,
  ];
  try {
    shelf.sum(0, ...failing(), 1);
  } catch (error) {
    results.push((error as Error).message);
  }
  return results;
}
