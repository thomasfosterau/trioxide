// Object literals that both typed code and code that takes any value use. Their objects are the
// same ones for both, whoever changes them. `Object(value)` is the same object, but the compiler loses
// track of what it is.

interface Item {
  id: number;
  label: string;
  count: number;
  next: Item | undefined;
}

const seen: unknown[] = [];

function keep(value: unknown): void {
  seen.push(value);
}

function make(id: number, next: Item | undefined): Item {
  const item: Item = { id, label: `item ${id}`, count: 0, next };
  return item;
}

function bump(item: Item, by: number): number {
  item.count += by;
  return item.count;
}

function read(value: any, name: string): unknown {
  return value[name];
}

function sameObject(): void {
  const first = make(1, undefined);
  const second = make(2, first);
  keep(first);
  keep(second);
  keep(second.next);
  bump(first, 5);
  console.log(seen[0] === seen[2], seen[0] === seen[1], (seen[0] as any).count);
  console.log(read(second, "label"), read(second, "missing"), read(read(second, "next"), "id"));
  console.log(Object.keys(second as object).join(), JSON.stringify(seen[0]));
  console.log(typeof (seen[0] as any).toString, String(seen[0]), (seen[0] as any).constructor === Object);
  console.log(Object.prototype.hasOwnProperty.call(seen[0], "count"), "label" in (seen[1] as object));
  for (const key in seen[1] as any) console.log(key);
}

// Each literal gives other properties, or gives them in another order.
interface Shape {
  kind: string;
  width?: number;
  height?: number;
  radius?: number;
}

function shape(which: number): Shape {
  if (which === 0) return { kind: "square", width: 2 };
  if (which === 1) return { kind: "rectangle", height: 3, width: 4 };
  if (which === 2) return { radius: 1, kind: "circle" };
  return { kind: "line", width: 5, height: undefined };
}

function area(it: Shape): number {
  if (it.radius !== undefined) return 3 * it.radius * it.radius;
  return (it.width ?? 0) * (it.height ?? it.width ?? 0);
}

function describe(value: any): string {
  const entries = Object.entries(value).map(([key, it]) => `${key}=${it}`);
  return `${entries.join()} ${"height" in value} ${value.height}`;
}

function shapes(): void {
  let total = 0;
  for (let which = 0; which < 4; which++) {
    const it = shape(which);
    total += area(it);
    console.log(unknown[0](Object(it)));
  }
  console.log(total);
}

// Untyped code assigns some of the properties.
interface State {
  level: number;
  title: string;
  steps: number;
}

function raise(value: any): void {
  value.level = value.level + 1;
  value.title += "!";
  value.level++;
}

function levels(): void {
  const state: State = { level: 1, title: "a", steps: 0 };
  for (let i = 0; i < 3; i++) {
    state.steps += state.level;
    unknown[1](Object(state));
  }
  console.log(state.level, state.title, state.steps);
  const copy = { ...state, steps: -1 };
  console.log(copy.level, copy.steps, state.steps);
}

// Functions in them get the object as `this`.
interface Counter {
  value: number;
  add(by: number): number;
  reset: () => void;
}

function counter(start: number): Counter {
  const it: Counter = {
    value: start,
    add(by) {
      this.value += by;
      return this.value;
    },
    reset: () => {
      it.value = start;
    },
  };
  return it;
}

function useCounter(value: any): number {
  value.add(10);
  return value.value;
}

function counters(): void {
  const it = counter(3);
  it.add(1);
  console.log(unknown[2](Object(it)), it.value, it.add(1));
  it.reset();
  console.log(it.value, Object.keys(it).join());
  const { add } = it as any;
  try {
    add(1);
  } catch (error) {
    console.log(error instanceof TypeError);
  }
}

// Only code that doesn't know them uses these.
function options(): void {
  const others: unknown[] = [];
  others.push({ a: 1, b: "two" });
  const last = others[others.length - 1] as any;
  last.c = 3;
  delete last.a;
  console.log(JSON.stringify(last));
}

function extras(): void {
  const item = make(7, undefined);
  const any = item as any;
  any.extra = "kept";
  keep(item);
  bump(item, 2);
  console.log((seen[seen.length - 1] as any).extra, Object.keys(item).join());
  const weak = new WeakMap<object, number>([[item, 1]]);
  console.log(weak.get(any), new Set([item, any]).size);
}

function frozen(): void {
  const settings = { depth: 3, name: "settings" };
  Object.freeze(settings);
  console.log(settings.depth, Object.isFrozen(settings), settings.name);
}

function many(): void {
  let sum = 0;
  let last: Item | undefined;
  for (let i = 0; i < 1000; i++) {
    const item = make(i, i % 10 === 0 ? undefined : last);
    sum += bump(item, i);
    if (i % 3 === 0) sum += read(item, "count") as number;
    last = item;
  }
  console.log(sum);
}

// Which of these a call runs isn't known.
const unknown: ((value: any) => unknown)[] = [describe, raise, useCounter];

interface Cell {
  value: number;
  set?: (value: number) => void;
  read(): number;
}

// Some have the property from the start, and others get it later.
function cell(value: number, isFixed: boolean): Cell {
  const it: Cell = isFixed
    ? { value, set: () => {}, read: () => it.value }
    : { value, read: () => it.value };
  return it;
}

function cells(): void {
  const all = [cell(1, true), cell(2, false), cell(3, false)];
  const before = Object.keys(Object(all[1])).join();
  const late = all[2]!;
  const seen = Object(late);
  late.set = (value) => {
    late.value = value;
  };
  late.set(9);
  for (const it of all) console.log(it.read(), Object.keys(Object(it)).join());
  console.log(before, typeof seen.set, seen === Object(late));
}

export function main(): void {
  sameObject();
  shapes();
  levels();
  counters();
  options();
  extras();
  frozen();
  many();
  cells();
}
