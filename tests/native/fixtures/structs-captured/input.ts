// Functions that use variables which hold instances and never change get the instances themselves.

class Counter {
  count = 0;
  constructor(readonly name: string) {}
  add(by: number): number {
    this.count += by;
    return this.count;
  }
}

class Item {
  next: Item | null = null;
  listeners: (() => number)[] = [];
  constructor(readonly id: number) {}
}

function find(items: Item[], id: number): Item | null {
  for (const item of items) if (item.id === id) return item;
  return null;
}

function store(initial: number) {
  let state = initial;
  const listeners = new Set<(value: number) => void>();
  return {
    get: () => state,
    set: (value: number) => {
      state = value;
      for (const listener of listeners) listener(state);
    },
    subscribe: (listener: (value: number) => void) => {
      listeners.add(listener);
      listener(state);
      return () => listeners.delete(listener);
    },
  };
}

/** Closures that nothing calls directly, in several depths. */
function nested(counter: Counter): (() => () => number)[] {
  const other = new Counter('other');
  const made: (() => () => number)[] = [];
  for (let i = 1; i <= 2; i++) {
    const own = new Counter(`own ${i}`);
    made.push(() => {
      const inner = new Counter('inner');
      return () => counter.add(i) + other.add(10 * i) + own.add(100 * i) + inner.add(1000);
    });
  }
  return made;
}

/** Variables that can also be `null` or `undefined`. */
function optional(items: Item[]): string {
  const found = find(items, 2);
  const missing = find(items, 7);
  const maybe: Item | undefined = items[9];
  const show = () => `${found?.id} ${missing === null} ${maybe === undefined} ${found!.next?.id}`;
  const before = show();
  found!.next = items[0]!;
  return `${before}, ${show()}`;
}

/** Cycles through what functions hold, which only the collector frees. */
function cycles(): number {
  let sum = 0;
  for (let i = 0; i < 300; i++) {
    const first = new Item(i);
    const second = new Item(i + 1);
    first.next = second;
    second.next = first;
    first.listeners.push(() => second.id + first.id);
    second.listeners.push(() => first.listeners.length);
    for (const listener of [...first.listeners, ...second.listeners]) sum += listener();
  }
  return sum;
}

function* numbers(counter: Counter): Generator<number> {
  const own = new Counter('generator');
  const both = () => counter.add(1) + own.add(1);
  yield both();
  yield both();
}

async function waits(counter: Counter): Promise<number> {
  const own = new Counter('async');
  const later = async (by: number) => {
    await null;
    return own.add(by) + counter.add(by);
  };
  return (await later(1)) + (await later(2));
}

/** A class and an object with methods, which are JavaScript functions with captures. */
function classes(counter: Counter): string {
  const own = new Counter('class');
  class Uses {
    field = own.add(1);
    constructor(readonly by: number) {
      counter.add(by);
    }
    total(): number {
      return this.field + own.count + counter.count + this.by;
    }
    static made(): Uses {
      return new Uses(own.add(5));
    }
  }
  const object: Record<string, unknown> = {
    method() {
      return own.name + counter.name;
    },
    get value() {
      return own.count;
    },
  };
  const uses = [new Uses(1), Uses.made()];
  const method = object['method'] as () => string;
  return `${uses.map((it) => it.total()).join()} ${method()} ${String(object['value'])}`;
}

/** One that changes, or that a function uses before it is there, is still shared. */
function changed(): string {
  let current = new Counter('first');
  const read = () => current.name;
  const before = read();
  current = new Counter('second');
  const early = () => late.name;
  let error = '';
  try {
    early();
  } catch (thrown) {
    error = (thrown as Error).name;
  }
  const late = new Counter('late');
  return `${before} ${read()} ${error} ${early()}`;
}

export async function main(): Promise<void> {
  const values: number[] = [];
  const numbersOf = store(1);
  const stop = numbersOf.subscribe((value) => values.push(value * 2));
  numbersOf.set(5);
  console.log(stop(), stop(), numbersOf.get());
  numbersOf.set(6);
  console.log(values);

  const counter = new Counter('shared');
  const made = nested(counter).map((make) => make());
  console.log(made.map((add) => add()), made.map((add) => add()), counter.count);

  console.log(optional([new Item(1), new Item(2)]));
  console.log(cycles());
  console.log([...numbers(counter)], await waits(counter));
  console.log(classes(counter));
  console.log(changed());
}
