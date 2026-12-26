// Classes whose instances are thrown stay structs, and `instanceof` gives them back.

function print(text: string): void {
  console.log(text);
}

class Signal {
  constructor(
    readonly kind: string,
    readonly value: number,
  ) {}

  weight(): number {
    return this.value * 2 + this.kind.length;
  }
}

function find(n: number): number {
  if (n % 3 === 0) throw new Signal('found', n);
  if (n === 5) throw 'five';
  if (n === 7) return missing(undefined).value;
  return n;
}

function missing(it: Signal | undefined): Signal {
  return it!;
}

function signals(): void {
  let total = 0;
  for (let i = 0; i < 10; i++) {
    try {
      total += find(i);
    } catch (error) {
      if (error instanceof Signal) {
        total += error.value + error.kind.length;
        print(`${error.kind} ${error.weight()} ${error.value > 3}`);
      } else if (typeof error === 'string') {
        print(`text ${error}`);
      } else {
        print(`other ${error instanceof TypeError} ${(error as Error).message}`);
      }
    }
  }
  print(String(total));
}

// A family of classes, told apart where they are caught.
class Failure {
  attempts = 0;
  constructor(readonly code: number) {}
  describe(): string {
    return `failure ${this.code} after ${this.attempts}`;
  }
}

class Timeout extends Failure {
  constructor(
    code: number,
    readonly after: number,
  ) {
    super(code);
  }
  override describe(): string {
    return `timeout ${this.code} after ${this.after}ms, ${this.attempts}`;
  }
}

class Refused extends Failure {
  constructor(readonly host: string) {
    super(111);
  }
}

function connect(attempt: number): string {
  if (attempt === 0) throw new Timeout(110, 250);
  if (attempt === 1) throw new Refused('localhost');
  if (attempt === 2) throw new Failure(1);
  if (attempt === 3) throw new RangeError('no more');
  return 'connected';
}

function retry(first: number): string {
  let last: unknown;
  for (let attempt = first; ; attempt++) {
    try {
      return `${connect(attempt)} ${last instanceof Failure ? last.describe() : 'at once'}`;
    } catch (error) {
      if (!(error instanceof Failure)) {
        if (attempt === 3) {
          print(`${error}`);
          continue;
        }
        throw error;
      }
      error.attempts += attempt + 1;
      if (last instanceof Failure) error.attempts += last.attempts;
      last = error;
      if (error instanceof Timeout) print(`${error.after} ${error.describe()}`);
      else if (error instanceof Refused) print(`${error.host} ${error.describe()}`);
      else print(error.describe());
    }
  }
}

// The object is the same however often the instance is thrown, and shows what it holds now.
function rethrown(): void {
  const failure = new Failure(7);
  const seen: unknown[] = [];
  for (let i = 0; i < 3; i++) {
    try {
      try {
        throw failure;
      } catch (error) {
        seen.push(error);
        failure.attempts++;
        throw error;
      } finally {
        failure.attempts += 10;
      }
    } catch (error) {
      seen.push(error);
      print(`${error === failure} ${error instanceof Failure && error === failure}`);
      print(JSON.stringify(error));
      print(`${(error as { attempts: number }).attempts}`);
    }
  }
  print(String(seen.every((it) => it === seen[0])));
  print(String(new Set(seen).size));
  print(Object.entries(seen[0] as object).join(' '));
}

// What it holds is copied to the object.
class Rejection {
  constructor(
    readonly reasons: string[],
    readonly place: { line: number; column: number },
    readonly inner?: Rejection,
  ) {}
}

function reject(depth: number): never {
  if (depth === 0) throw new Rejection(['deep'], { line: 1, column: 2 });
  try {
    return reject(depth - 1);
  } catch (error) {
    if (error instanceof Rejection) {
      throw new Rejection([...error.reasons, `level ${depth}`], { line: depth, column: error.place.column + 1 }, error);
    }
    throw error;
  }
}

function nested(): void {
  try {
    reject(2);
  } catch (error) {
    print(JSON.stringify(error));
    if (error instanceof Rejection) {
      print(`${error.reasons.length} ${error.place.column} ${error.inner?.inner?.reasons[0]}`);
      const { reasons, place } = error;
      print(`${reasons.join()} ${place.line}`);
    }
    console.log(error);
    console.log('nested', { error });
  }
}

// Code that knows nothing of the class.
function show(it: unknown): string {
  if (typeof it !== 'object' || it === null) return String(it);
  return `${typeof it} ${Object.keys(it).join()} ${String(it)} ${'code' in it} ${it.constructor.name}`;
}

function unknown(): void {
  for (let attempt = 0; attempt < 4; attempt++) {
    try {
      connect(attempt);
    } catch (error) {
      print(attempt === 3 ? String(error) : show(error));
      const copy = { ...(error as object) };
      print(JSON.stringify(copy));
      (error as { note?: string }).note = `seen ${attempt}`;
      try {
        throw error;
      } catch (again) {
        print(String((again as { note?: string }).note));
        if (again instanceof Timeout) print(again.describe());
      }
    }
  }
}

function test(it: unknown): string {
  return it instanceof Timeout ? `timeout ${it.after}` : it instanceof Failure ? `failure ${it.code}` : 'nothing';
}

async function later(n: number): Promise<number> {
  await null;
  if (n > 1) throw new Timeout(n, n * 10);
  return n;
}

async function rejected(): Promise<void> {
  for (let i = 0; i < 4; i++) {
    try {
      print(`resolved ${await later(i)}`);
    } catch (error) {
      if (error instanceof Timeout) print(`rejected ${error.describe()}`);
    }
  }
  const all = await Promise.allSettled([later(1), later(2), later(3)]);
  print(all.map((it) => (it.status === 'fulfilled' ? it.value : test(it.reason))).join());
  await later(5).catch((error: unknown) => print(test(error)));
  await Promise.reject(new Refused('nowhere')).catch((error: unknown) => print(test(error)));
}

// `instanceof` in a closure and for a variable that changes.
function closures(): void {
  let last: unknown = new Failure(3);
  const read = (): string => (last instanceof Failure ? last.describe() : 'none');
  print(read());
  last = 4;
  print(read());
  try {
    throw new Timeout(1, 2);
  } catch (error) {
    if (error instanceof Timeout) {
      const describe = (): string => error.describe();
      last = error;
      print(`${describe()} ${read()} ${test(last)}`);
    }
  }
}

// What a thrown instance holds is used where that is, unless something changes it meanwhile.
class Item {
  constructor(public name: string) {}

  shown(): string {
    return `item ${this.name}`;
  }
}

class Store {
  current: Item | null = new Item('first');

  take(): Item | null {
    const taken = this.current;
    this.current = null;
    return taken;
  }
}

const store = new Store();

class Held {
  // Making one changes what the caller may be looking at.
  taken = store.take();
  item: Item;

  constructor(name: string) {
    this.item = new Item(name);
  }
}

function emptied(held: Held, item: Item): string {
  held.item = new Item('other');
  return `${item.shown()} ${held.item.shown()}`;
}

function shownAfter(item: Item | null, _: string): string {
  return item ? item.shown() : 'nothing';
}

function throwHeld(name: string): string {
  try {
    throw new Held(name);
  } catch (error) {
    if (!(error instanceof Held)) return 'something else';
    const first = emptied(error, error.item);
    const item = error.item;
    error.item = new Item('last');
    return `${first} ${item.shown()} ${error.taken?.shown()} ${error.item.name}`;
  }
}

function replacing(): string {
  try {
    throw new Held('replaced');
  } catch (error) {
    if (!(error instanceof Held)) return 'something else';
    const { item } = error;
    return shownAfter(error.item, `${(error = null)}`) + item.name;
  }
}

function borrowed(): void {
  print(shownAfter(store.current, throwHeld('a')));
  store.current = new Item('second');
  print(throwHeld('b'));
  print(throwHeld('c'));
  print(replacing());
}

export async function main(): Promise<void> {
  signals();
  print(retry(0));
  print(retry(4));
  rethrown();
  nested();
  unknown();
  closures();
  borrowed();
  await rejected();
}
