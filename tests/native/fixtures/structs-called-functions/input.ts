// Objects that factories make, whose functions the program only calls through them.

const log = (...values: unknown[]) => console.log(...values);

// Variables that several functions share, of every kind.
function createCounter(start: number, name: string) {
  let count = start;
  let isOpen = true;
  let label = name;
  let last: number | undefined;
  const limit = start + 5;
  return {
    get: () => count,
    add(by: number) {
      if (isOpen && count + by <= limit) {
        last = count;
        count += by;
      }
      return count;
    },
    close: () => {
      isOpen = false;
      label += "!";
    },
    describe: () => `${label} ${count} ${isOpen} ${last}`,
    reset() {
      count = start;
      last = undefined;
    },
  };
}

function counters() {
  const a = createCounter(1, "a");
  const b = createCounter(10, "b");
  a.add(2);
  a.add(100);
  b.add(1.5);
  b.close();
  b.add(1);
  log(a.get(), b.get(), a.describe(), b.describe());
  a.reset();
  log(a.describe(), b.describe());
}

// A constant that the functions of its object use.
interface Node {
  value: number;
  next: Node | undefined;
  sum: () => number;
  link: (to: Node) => Node;
  each: (visit: (value: number) => void) => void;
}
function createNode(value: number): Node {
  const node: Node = {
    value,
    next: undefined,
    sum: () => node.value + (node.next ? node.next.sum() : 0),
    link(to) {
      node.next = to;
      return node;
    },
    each(visit) {
      [1, 2].forEach((it) => visit(node.value * it));
      node.next?.each(visit);
    },
  };
  return node;
}

function nodes() {
  const first = createNode(1);
  const last = first.link(createNode(2)).next!;
  last.link(createNode(3));
  const seen: number[] = [];
  first.each((it) => seen.push(it));
  log(first.sum(), last.sum(), seen.join());
  // A cycle, which only the collector frees.
  for (let i = 0; i < 1000; i++) {
    const one = createNode(i);
    one.link(createNode(i)).next!.link(one);
  }
}

// The object is used in the factory after it is there, and so is what its functions share.
function createStore(initial: number) {
  let state = initial;
  let changes = 0;
  const listeners: ((state: number) => void)[] = [];
  const store = {
    kind: "store",
    set(next: number) {
      state = next;
      changes++;
      listeners.forEach((listener) => listener(state));
    },
    get: () => state,
    subscribe(listener: (state: number) => void) {
      listeners.push(listener);
      return () => {
        listeners.splice(listeners.indexOf(listener), 1);
      };
    },
    changes: () => changes,
    double() {
      store.set(store.get() * 2);
      return store.kind;
    },
  };
  store.set(initial + 1);
  state += 10;
  return store;
}

function stores() {
  const store = createStore(1);
  const seen: number[] = [];
  const stop = store.subscribe((it) => seen.push(it));
  log(store.double(), store.get(), store.changes());
  stop();
  store.set(5);
  log(store.get(), seen.join(), store.changes());
}

// What the variables hold when the literal is evaluated, and later.
function createLate() {
  let n = 1;
  let after = 1;
  const before = n++;
  const it = {
    now: n++,
    get: () => n,
    then: n * 10,
    after: () => after,
  };
  after = 7;
  return { it, before };
}

function createEach(count: number) {
  const all = [];
  let total = 0;
  for (let i = 0; i < count; i++) {
    let own = i;
    all.push({
      add: (by: number) => {
        own += by;
        total += by;
        return own;
      },
      index: () => i,
      total: () => total,
    });
  }
  return all;
}

function loops() {
  const { it, before } = createLate();
  log(before, it.now, it.then, it.get(), it.after());
  const all = createEach(3);
  all[0]!.add(5);
  all[2]!.add(1);
  log(all.map((it) => `${it.add(0)} ${it.index()} ${it.total()}`).join());
}

// Functions that use `this`, one another, and functions around the object.
function createStack<T>(name: string) {
  const items: T[] = [];
  let pushes = 0;
  const check = () => {
    if (items.length > 3) {
      throw new RangeError(`${name} is full after ${pushes}`);
    }
  };
  return {
    name,
    push(item: T) {
      items.push(item);
      pushes++;
      check();
      return this.size();
    },
    pop: () => items.pop(),
    size: () => items.length,
    peek(or: T) {
      return items[items.length - 1] ?? or;
    },
    title() {
      return `${this.name}: ${this.size()}`;
    },
  };
}

function stacks() {
  const stack = createStack<string>("letters");
  log(stack.push("a"), stack.push("b"), stack.peek("z"), stack.title());
  try {
    stack.push("c");
    stack.push("d");
  } catch (error) {
    log((error as Error).message, stack.size());
  }
  log(stack.pop(), stack.pop(), stack.title());
  const numbers = createStack<number>("numbers");
  log(numbers.peek(4), numbers.push(1), numbers.pop(), numbers.pop());
}

// Closures inside such functions, parameters that change, and `var`s.
function createTimer(step: number, unit = "s") {
  var ticks = 0;
  const marks = new Map<string, number>();
  return {
    tick(times: number) {
      for (let i = 0; i < times; i++) {
        ticks += step;
      }
      step = step * 2;
      return ticks;
    },
    mark(name: string) {
      const store = () => marks.set(name, ticks);
      store();
      return marks.size;
    },
    read: (name: string) => `${marks.get(name) ?? "none"}${unit}`,
    later: () => () => {
      ticks += 1;
      return ticks;
    },
  };
}

function timers() {
  const timer = createTimer(2);
  timer.tick(3);
  log(timer.mark("a"), timer.tick(1), timer.mark("b"), timer.read("a"), timer.read("b"), timer.read("c"));
  const later = timer.later();
  log(later(), later(), timer.tick(0));
}

// Functions that are values too, objects that are copied, and methods that are optional.
function createLoose(value: number) {
  let n = value;
  return { bump: () => ++n, read: () => n, twice: () => n * 2 };
}

interface Plugin {
  name: string;
  run?: () => number;
}

function loose() {
  const one = createLoose(1);
  const { bump } = one;
  bump();
  const list = [one.read, one.bump];
  log(list.map((it) => it()).join(), one.twice(), one.read === one.read);
  const copy = { ...createLoose(5) };
  copy.bump();
  log(copy.read(), Object.keys(copy).join());
  let runs = 0;
  const plugins: Plugin[] = [{ name: "a", run: () => ++runs }, { name: "b" }];
  log(plugins.map((it) => it.run?.() ?? it.name).join(), runs);
}

// Two literals of one kind.
interface Shape {
  area: () => number;
  name: string;
}
const square = (side: number): Shape => ({ name: "square", area: () => side * side });
const circle = (radius: number): Shape => ({ name: "circle", area: () => Math.round(3 * radius * radius) });

// The functions run while their constant has no value yet.
function early() {
  const run = (it: () => number) => it();
  try {
    const self = { first: run(() => self.second), second: 2, get: () => self.first };
    log(self.get());
  } catch (error) {
    log((error as Error).name);
  }
  const read = () => own.get();
  const own = { value: 3, get: () => own.value };
  log(read());
}

// Objects that stay in the function that makes them, and those that generators and async
// functions make.
function local(by: number) {
  let n = by;
  const it = { up: () => (n += by), get: () => n, all: () => it.get() + it.up() };
  it.up();
  let total = 0;
  for (let i = 0; i < 3; i++) {
    let m = i;
    const each = { next: () => ++m, base: i };
    total += each.next() * 10 + each.next() + each.base;
  }
  return `${it.all()} ${total}`;
}
function* numbers(limit: number) {
  let n = 0;
  const state = { step: () => ++n, isDone: () => n >= limit };
  while (!state.isDone()) {
    yield state.step();
  }
}
async function awaited(from: number) {
  let n = from;
  const state = { add: (by: number) => (n += by), read: () => n };
  await null;
  state.add(1);
  await null;
  return state.read();
}
function flags(kind: number) {
  let n = 0;
  switch (kind) {
    case 0:
      const it = { up: () => ++n, twice: () => it.up() + it.up() };
      return it.twice();
    default:
      try {
        return it.twice();
      } catch (error) {
        return (error as Error).name;
      }
  }
}

// Names that Rust or the struct has.
function createNames(type: number, header: string) {
  let count = 0;
  return {
    count: () => ++count,
    type: () => type,
    header: () => header,
    value: count,
    face: () => `${type}${header}${count}`,
  };
}

// Optional calls.
interface Item {
  value: number;
  next: Item | null;
  total(from: number): number;
  visit(seen: number[]): void;
}
const createItem = (value: number, next: Item | null): Item => {
  const item: Item = {
    value,
    next,
    total: (from) => item.next?.total(from + item.value) ?? from + item.value,
    visit(seen) {
      seen.push(item.value);
      item.next?.visit(seen);
    },
  };
  return item;
};
function optional() {
  const list = createItem(1, createItem(2, createItem(3, null)));
  const seen: number[] = [];
  const none = [list].find((it) => it.value > 1);
  list.visit(seen);
  const by = (by: number) => {
    seen.push(by);
    return by;
  };
  log(list.total(0), none?.total(by(7)), list.next?.total?.(by(8)), seen.join());
  try {
    none!.total(by(9));
  } catch (error) {
    log((error as Error).name, seen.length);
  }
}

export function main() {
  optional();
  log(local(2), [...numbers(3)].join(), flags(0), flags(1));
  awaited(4).then((it) => log("awaited", it));
  counters();
  nodes();
  stores();
  loops();
  stacks();
  timers();
  loose();
  log([square(2), circle(2)].map((it) => `${it.name} ${it.area()}`).join());
  early();
  const names = createNames(1, "h");
  names.count();
  log(names.count(), names.type(), names.header(), names.value, names.face());
}
