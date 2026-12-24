// Instances in top-level variables that functions use, and in variables that closures share.

class Entry {
  next: Entry | null = null;
  constructor(
    readonly key: string,
    public value: number,
  ) {}
}

class Table {
  first: Entry | null = null;
  size = 0;
  set(key: string, value: number): Entry {
    for (let entry = this.first; entry; entry = entry.next) {
      if (entry.key === key) {
        entry.value = value;
        return entry;
      }
    }
    const entry = new Entry(key, value);
    entry.next = this.first;
    this.first = entry;
    this.size++;
    return entry;
  }
  get(key: string): number | undefined {
    let entry = this.first;
    while (entry && entry.key !== key) entry = entry.next;
    return entry?.value;
  }
}

function lookUp(key: string): number {
  return table.get(key) ?? -1;
}

const table = new Table();
let latest: Entry | null = null;
let unset: Entry | undefined;
var hoisted = new Entry('hoisted', 1);

function remember(key: string, value: number): void {
  latest = table.set(key, value);
}

function forget(): Entry | null {
  const was = latest;
  latest = null;
  return was;
}

function count(by: number): number {
  hoisted.value += by;
  if (hoisted.value > 5) hoisted = new Entry('replaced', 0);
  return hoisted.value;
}

// Every node is in a cycle, and the variable is all that keeps them.
class Ring {
  next: Ring;
  constructor(readonly id: number) {
    this.next = this;
  }
}
let ring: Ring | undefined;

function insert(id: number): void {
  const added = new Ring(id);
  if (ring) {
    added.next = ring.next;
    ring.next = added;
  }
  ring = added;
}

function around(): number {
  let sum = 0;
  let node = ring;
  if (!node) return -1;
  do {
    sum = (sum * 31 + node.id) % 1_000_003;
    node = node.next;
  } while (node !== ring);
  return sum;
}

class Late {
  constructor(public x: number) {}
}
function useLate(): number {
  return late.x++;
}
let error = '';
try {
  useLate();
} catch (thrown) {
  error = String(thrown);
}
const late = new Late(3);

// Used by another module, so not a struct.
class Exported {
  constructor(public x: number) {}
}
export const shared = new Exported(5);
export function readShared(): number {
  return shared.x++;
}

class Counter {
  count = 0;
  constructor(readonly step: number) {}
  increment = 5;
  each(values: number[]): number {
    values.forEach((value) => {
      this.count += value * this.step;
    });
    return this.count;
  }
  later(): () => number {
    return () => ++this.count;
  }
}

function counters(): void {
  const counter = new Counter(2);
  console.log(counter.each([1, 2, 3]), [4, 5].map((x) => x * counter.count));
  const later = counter.later();
  later();
  console.log(later(), counter.count);
  let current: Counter | null = null;
  const swap = (step: number) => {
    current = step > 0 ? new Counter(step) : null;
  };
  const show = () => (current ? current.step : 'none');
  const before = show();
  swap(4);
  const during = show();
  swap(-1);
  console.log(before, during, show());
}

// Each iteration has its own variable.
function loops(): void {
  const all: (() => number)[] = [];
  for (let counter = new Counter(1); counter.step < 3; counter = new Counter(counter.step + 1)) {
    all.push(() => counter.count * 10 + counter.step);
    counter.count = counter.step;
  }
  for (let i = 0; i < 3; i++) {
    const counter = new Counter(i);
    let other: Counter | undefined;
    all.push(() => {
      other ??= counter;
      return ++other.count + counter.count;
    });
  }
  console.log(all.map((run) => run() + run()));
}

// Closures in its fields can hold the instance they are in, which makes a cycle.
class Listener {
  handler: (() => number) | null = null;
  own = () => this.id;
  other: Listener | null = null;
  constructor(public id: number) {}
}
function listeners(): void {
  let sum = 0;
  for (let i = 0; i < 5000; i++) {
    const listener = new Listener(i);
    listener.handler = () => listener.id;
    const next = new Listener(1);
    next.other = listener;
    listener.other = next;
    const { handler } = { handler: listener.handler };
    const own = listener.other.own;
    sum += handler() + own() + (listener.handler === handler ? 1 : 0);
  }
  console.log(sum);
}

function early(): string {
  const read = () => value.x;
  let result = '';
  try {
    read();
  } catch (thrown) {
    result = String(thrown);
  }
  const value = new Late(6);
  return `${result} ${read()}`;
}

class Param {
  constructor(public x: number) {}
}
function adder(param: Param, by: number): () => number {
  const add = () => (param.x += by);
  add();
  if (by > 10) param = new Param(1);
  return add;
}

function order(): void {
  const first = new Param(1);
  function hoisted(): number {
    return late.x + first.x;
  }
  var late = new Param(2);
  console.log(hoisted());
  late = new Param(5);
  console.log(hoisted());
}

async function awaiting(): Promise<number> {
  const param = new Param(1);
  const bump = async () => {
    await null;
    return param.x++;
  };
  return (await bump()) + (await bump()) * 10 + param.x * 100;
}

export async function main(): Promise<void> {
  counters();
  loops();
  listeners();
  const param = new Param(0);
  const add = adder(param, 3);
  add();
  console.log(early(), param.x, adder(new Param(1), 20)(), adder(param, 1)());
  order();
  console.log(await awaiting());
  for (let i = 0; i < 20; i++) remember(`k${i % 7}`, i);
  console.log(table.size, lookUp('k3'), lookUp('none'), latest!.key, latest === table.set('k5', 1));
  console.log(forget()?.value, forget()?.value, latest === null, unset === undefined);
  unset = table.first ?? undefined;
  console.log(unset?.key, unset === table.first);
  console.log(count(1), count(2), count(3), count(4), hoisted.key);
  for (let round = 0; round < 50; round++) {
    ring = undefined;
    for (let i = 0; i < 100; i++) insert(i + round);
  }
  console.log(around());
  ring = undefined;
  console.log(around(), error, useLate(), useLate(), late.x);
  console.log(readShared(), shared);
  try {
    latest!.value = 1;
  } catch (thrown) {
    console.log(String(thrown));
  }
}
