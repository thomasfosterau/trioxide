// Uses of classes that extend each other in which it matters which class an instance is of.

class Item {
  #uses = 0;
  size = this.measure();
  constructor(protected weight: number) {}
  measure(): number {
    return 5;
  }
  #used(): number {
    return ++this.#uses;
  }
  use(): number {
    return this.#used();
  }
  /** What overrides this has fewer parameters. */
  move(x: number, y: number, by?: () => number): number {
    return x + y + (by ? by() : 0);
  }
  chain(): this {
    return this;
  }
}

class Heavy extends Item {
  weight = 50;
  note?: string;
  measure(): number {
    return this.weight === undefined ? -1 : this.weight;
  }
  move(x: number): number {
    return x;
  }
}

class Marked extends Item {
  note = 'marked';
  owner: Item | null = null;
  constructor(owner?: Item) {
    super(owner ? owner.use() : 2);
    if (!owner) return;
    this.owner = owner;
  }
  move(): number {
    return super.move(1, 2) + this.weight;
  }
}

class Deep extends Marked {
  constructor(
    readonly depth: number,
    owner: Item,
  ) {
    super(owner);
  }
  use(): number {
    return super.use() * 100;
  }
}

function show(item: Item | null | undefined): void {
  console.log(
    item instanceof Item,
    item instanceof Marked,
    item instanceof Deep,
    item ? (item as Marked).note : 'none',
    item ? (item as Deep).depth : 'none',
  );
}

function largest(items: Item[]): Item | undefined {
  let found: Item | undefined;
  for (const item of items) if (!found || item.size > found.size) found = item;
  return found;
}

/** A property that is a method in one class and a field in another. */
class Task {
  done = false;
}
class Runs extends Task {
  run(): string {
    this.done = true;
    return 'run';
  }
}
class Holds extends Task {
  run = () => 'held';
}
function start(task: Task): void {
  console.log((task as Runs).run(), task.done);
}

/** Uses that keep a whole family as objects. */
class Listed {
  a = 1;
}
class ListedToo extends Listed {
  b = 2;
}
class Accessed {
  value = 1;
}
class AccessedToo extends Accessed {
  get double(): number {
    return this.value * 2;
  }
}
class Reset {
  value: number | undefined = 1;
}
class ResetToo extends Reset {
  value: number | undefined;
}
class Late {
  constructor(readonly value: number) {}
}
class LateToo extends Late {
  constructor() {
    const value = 3;
    super(value);
  }
}
class Arrow {
  value = 4;
  read(): number {
    return this.value;
  }
}
class ArrowToo extends Arrow {
  read(): number {
    const read = () => super.read() + 1;
    return read();
  }
}
class Endless {
  constructor(readonly depth: number) {}
}
class EndlessToo extends Endless {
  next = new EndlessToo(this.depth + 1);
}

function attempt(run: () => unknown): void {
  try {
    console.log('returned', run());
  } catch (error) {
    console.log(error instanceof RangeError ? 'RangeError' : String(error));
  }
}

export function main(): void {
  const items: Item[] = [new Item(1), new Heavy(1), new Marked()];
  for (let index = 0; index < 3; index++) items.push(new Deep(index, items[index]!));
  items.push(new Marked(items[1]));
  let calls = 0;
  for (const item of items) {
    show(item);
    console.log(item.size, item.move(3, 4, () => ++calls), item.use(), item.chain().use());
    (item as Heavy).note = `noted ${item.size}`;
    console.log((item as Heavy).note);
  }
  console.log(calls, largest(items)?.size, largest([])?.size);
  show(null);
  show(undefined);
  const others: unknown[] = [1, 'a', {}, items.length, null, new Listed()];
  for (const other of others) console.log(other instanceof Item, other instanceof Listed);
  console.log((items as unknown) instanceof Item);

  // Its elements are of a class that extends the other list's.
  const deep: Deep[] = [];
  deep.push(new Deep(7, items[0]!));
  let list: Item[] = deep;
  console.log(list.length, list[0]!.use());
  list = items;
  console.log(list.length, list[0]!.use());

  start(new Runs());
  start(new Holds());
  attempt(() => start(new Task()));

  console.log(Object.keys(new ListedToo()), new AccessedToo().double);
  console.log(new ResetToo().value, new LateToo().value, new ArrowToo().read());
  attempt(() => new EndlessToo(0).depth);
  attempt(() => new ArrowToo().read.name);
}
