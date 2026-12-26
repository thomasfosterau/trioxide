// Classes that extend `EventEmitter`, whose instances are structs until something uses them as one.
import Default, { EventEmitter, once } from 'node:events';

class Store extends EventEmitter {
  private items: number[] = [];
  total = 0;
  constructor(readonly name: string) {
    super();
    this.on('self', () => this.total++);
  }
  add(value: number): this {
    this.items.push(value);
    this.total += value;
    this.emit('add', value, this);
    return this;
  }
  get size(): number {
    return this.items.length;
  }
}

class Special extends Store {
  extra = 'x';
  constructor() {
    super('special');
  }
  override add(value: number): this {
    this.extra += value;
    return super.add(value * 2);
  }
}

class Plain extends Default {
  count = 0;
  label?: string;
  bump(): number {
    return ++this.count;
  }
  name(label: string): void {
    this.label = label;
  }
}

// Not a struct, as it calls a method of `EventEmitter` by `super`.
class Counting extends EventEmitter {
  calls = 0;
  override emit(name: string | symbol, ...args: unknown[]): boolean {
    this.calls++;
    return super.emit(name, ...args);
  }
}

// Nor this one, with a field instead of a method.
class Replaced extends EventEmitter {
  value = 1;
  override on = (): this => {
    this.value++;
    return this;
  };
}

class Tally extends EventEmitter {
  constructor(public value: number) {
    super();
  }
  up(): number {
    return ++this.value;
  }
}
class Down extends Tally {
  override up(): number {
    return --this.value;
  }
}

function attempt(action: () => unknown): void {
  try {
    console.log(action());
  } catch (error) {
    console.log(`${(error as Error).name}: ${(error as Error).message}`);
  }
}

export async function main(): Promise<void> {
  const store = new Store('a');
  const seen: unknown[] = [];
  store.on('add', function (this: Store, value: number, it: Store) {
    seen.push(value, this === store, it === store, it.total);
  });
  console.log(store.add(3).add(4).size, store.total, seen.join());
  console.log(store.emit('nothing'), store.emit('self'), store.total, store.listenerCount('add'), store.eventNames());
  console.log(Object.keys(store), JSON.stringify(store));
  console.log(store);

  const special = new Special();
  special.once('add', (value: number) => console.log('once', value));
  special.add(1).add(2);
  console.log(special.extra, special.total, special.size, special instanceof Store, special instanceof EventEmitter);
  console.log(special, [special][0] === special, { ...special });

  // Each is the first use of an instance as an object.
  const fresh = (): Plain => new Plain();
  console.log(JSON.stringify(fresh()), Object.keys(fresh()), { ...fresh() }, fresh());
  console.log('_events' in fresh(), Object.entries(fresh()).length, fresh().listeners('x'), fresh().eventNames());
  console.log((fresh() as unknown as { _eventsCount: number })._eventsCount, String(fresh()));
  const plain = fresh();
  plain.count = 7;
  plain.name('first');
  plain.on('a', () => plain.bump());
  plain.emit('a');
  console.log(plain.count, plain);
  // Listeners that change the list while it runs, and several of them.
  const second = (): void => console.log('second');
  plain.on('b', () => plain.off('b', second)).on('b', second);
  console.log(plain.emit('b'), plain.emit('b'), plain.listenerCount('b'));

  const counting = new Counting();
  counting.on('x', (value: number) => console.log('x', value));
  console.log(counting.emit('x', 1), counting.calls);
  const replaced = new Replaced();
  console.log(replaced.on().value, replaced.listenerCount('x'));

  const kinds: Record<string, new (value: number) => Tally> = { tally: Tally, down: Down };
  const tallies = ['tally', 'down'].map((name) => new kinds[name]!(5));
  for (const tally of tallies) tally.on('up', (by: number) => (tally.value += by));
  for (const tally of tallies) tally.emit('up', 10);
  console.log(tallies.map((it) => it.up()).join());

  attempt(() => store.emit('error', new Error('bad')));
  attempt(() => fresh().setMaxListeners(-1));
  attempt(() => fresh().on('x', undefined as never));
  store.removeAllListeners();
  console.log(store.add(1).total, store.getMaxListeners(), 'emit' in store, 'total' in store);
  const any = store as unknown as Record<string, unknown>;
  any.total = 50;
  any.note = 'n';
  console.log(store.total, any.note, Object.keys(any));

  const all: EventEmitter[] = [store, special, plain];
  for (const it of all) it.emit('add', 9, store);
  setImmediate(() => plain.emit('late', 1, 2));
  console.log('late', await once(plain, 'late'));
  let count = 0;
  for (let index = 0; index < 300; index++) {
    const it = new Store(`it ${index}`);
    if (index % 2 === 0) it.on('add', () => count++);
    it.add(index);
  }
  console.log(count);
}
