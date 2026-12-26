// Classes with iterators of their own, whose instances also go to code that doesn't know them.
class Bag {
  items: string[] = [];
  add(item: string): this {
    this.items.push(item);
    return this;
  }
  count(): number {
    return this.items.length;
  }
  [Symbol.iterator](): Iterator<string> {
    return this.items[Symbol.iterator]();
  }
}

// An instance is its own iterator.
class Down implements IterableIterator<number> {
  left: number;
  closed = 0;
  constructor(left: number) {
    this.left = left;
  }
  next(): IteratorResult<number> {
    return this.left > 0 ? { done: false, value: this.left-- } : { done: true, value: undefined };
  }
  return(): IteratorResult<number> {
    this.closed++;
    return { done: true, value: undefined };
  }
  [Symbol.iterator](): Down {
    return this;
  }
}

class Tree {
  value: number;
  children: Tree[];
  constructor(value: number, children: Tree[] = []) {
    this.value = value;
    this.children = children;
  }
  *[Symbol.iterator](): Generator<number> {
    yield this.value;
    for (const child of this.children) yield* child;
  }
  async *[Symbol.asyncIterator](): AsyncGenerator<string> {
    for (const value of this) yield `later ${value}`;
  }
}

class Sorted extends Tree {
  *[Symbol.iterator](): Generator<number> {
    yield* [...super[Symbol.iterator]()].sort((a, b) => a - b);
  }
}

function spread(it: any): string {
  return `${[...it].join()} ${Object.keys(it).join()}`;
}
function first(it: any): unknown {
  for (const value of it) return value;
}
async function wait(it: any): Promise<string> {
  const all: string[] = [];
  for await (const value of it) all.push(value);
  return all.join();
}

export async function main(): Promise<void> {
  const code: any = { spread, first, wait };
  const call = (name: string, it: unknown): any => code[name.toLowerCase()](it);

  const bag = new Bag().add('a').add('b');
  console.log(call('Spread', bag), bag.count(), [...bag].join(), new Set(bag).size);

  const down = new Down(5);
  console.log(call('First', down), down.left, down.closed);
  for (const value of down) if (value === 3) break;
  console.log(down.left, down.closed, call('Spread', down), down.next().done);

  const tree = new Tree(3, [new Tree(1, [new Tree(4)]), new Sorted(2, [new Tree(1)])]);
  console.log(call('Spread', tree), [...tree].join(), Math.max(...tree));
  console.log(await call('Wait', tree));
  for await (const value of new Sorted(2, [tree])) console.log(value);

  const unknown: any = [tree][0];
  console.log(typeof unknown[Symbol.iterator], unknown[Symbol.iterator].name, Symbol.asyncIterator in unknown);
}
