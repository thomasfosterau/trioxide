// Methods of instances, called where the compiler knows the type but not the value.
interface Entry {
  load?: boolean;
}
class Entries {
  data: Entry[];
  constructor(data: Entry[]) {
    this.data = data;
  }
  loads(): boolean {
    return this.data.some((it) => it.load === true);
  }
  count(): number {
    return this.data.length;
  }
}

function render(route: string, entries: Entries): string {
  return `${route} ${entries.loads()}`;
}

// A private method that a getter hands out.
class Handler {
  calls = 0;
  #handle([first, second]: number[]): number {
    this.calls++;
    return first! + second!;
  }
  get handle(): (values: number[]) => number {
    return this.#handle;
  }
}

// One that code which doesn't know it goes through.
class Bag {
  items: string[] = [];
  add(item: string): this {
    this.items.push(item);
    return this;
  }
  [Symbol.iterator](): Iterator<string> {
    return this.items[Symbol.iterator]();
  }
}

function spread(it: any): string {
  return [...it].join() + Object.keys(it).join();
}

// Things like that, which something throws.
class Problems extends Error {
  all: string[];
  constructor(all: string[]) {
    super('problems');
    this.all = all;
  }
  [Symbol.iterator](): Iterator<string> {
    return this.all[Symbol.iterator]();
  }
}
class Stop {
  all: string[];
  constructor(all: string[]) {
    this.all = all;
  }
  [Symbol.iterator](): Iterator<string> {
    return this.all[Symbol.iterator]();
  }
}
function fail(kind: number): never {
  if (kind > 1) throw new Stop(['x', 'y']);
  throw new Problems(['p', 'q']);
}


// An error, which has more than its properties.
class Failure extends Error {
  code: number;
  constructor(message: string, code: number) {
    super(message);
    this.code = code;
  }
  valueOf(): number {
    return this.code;
  }
  next(): number {
    return this.code + 1;
  }
}

function show(it: any): string {
  const kind = Object.prototype.toString.call(it);
  return `${it instanceof Error} ${kind} ${it.code} ${+it} ${it.stack.length > 5}`;
}

export function main(): void {
  const handlers: any = { render, spread };
  const made = new Entries([{ load: true }, {}]);
  const name = ['ren', 'der'].join('');
  console.log(made.count(), handlers[name]('/', made), render('/a', handlers.none ?? made));

  const handler = new Handler();
  const kept: any = [handler];
  console.log(handler.handle([1, 2]), kept[0].handle([3, 4]), handler.calls);
  console.log(handler.handle === kept[0].handle, Object.keys(kept[0]).join());

  const failure = new Failure('no', 1);
  console.log(failure.next(), show(failure), failure.next(), String(failure));

  const bag = new Bag().add('a').add('b');
  console.log(bag.add('c').items.join(), handlers[['spr', 'ead'].join('')](bag), bag.items.length);

  for (const kind of [1, 2]) {
    try {
      fail(kind);
    } catch (error) {
      const it: any = error;
      console.log([...it].join());
    }
  }
}
