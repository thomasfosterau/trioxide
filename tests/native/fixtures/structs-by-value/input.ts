// Objects of a few plain fields that nothing changes or compares, which are passed by value, and
// others like them of which a copy could be told apart.
interface Vec {
  x: number;
  y: number;
  z: number;
}

const ORIGIN: Vec = { x: 0, y: 0, z: 0 };
let latest: Vec | null = null;

const cross = (a: Vec, b: Vec): Vec => ({
  x: a.y * b.z - a.z * b.y,
  y: a.z * b.x - a.x * b.z,
  z: a.x * b.y - a.y * b.x,
});
const add = (a: Vec, b: Vec): Vec => ({ x: a.x + b.x, y: a.y + b.y, z: a.z + b.z });

function sums(): string {
  const all: Vec[] = [];
  for (let i = 0; i < 6; i++) all.push({ x: i, y: i * 2, z: 1 });
  let sum = ORIGIN;
  for (let i = 1; i < all.length; i++) sum = add(sum, cross(all[i - 1]!, all[i]!));
  latest = sum;
  const { x, y, z } = sum;
  const sorted = all.slice().sort((a, b) => b.x - a.x);
  const far = all.filter((it) => it.x > 2).map((it) => ({ ...it, x: it.x * 10 }));
  const last = all.at(-1) ?? ORIGIN;
  return [x, y, z, sorted[0]?.x, far.map((it) => `${it.x}/${it.y}`).join(), last.y, all[9]?.x].join(" ");
}

function find(all: Vec[], x: number): Vec | undefined {
  for (const it of all) if (it.x === x) return it;
  return undefined;
}

function parse(text: string): Vec | null {
  const parts = text.split(",").map(Number);
  if (parts.length !== 3) return null;
  return { x: parts[0]!, y: parts[1]!, z: parts[2]! };
}

class Point {
  readonly length: number;
  #scale = 2;
  constructor(readonly x: number, readonly y: number) {
    this.length = Math.hypot(this.x, this.y);
  }
  plus(other: Point): Point {
    return new Point(this.x + other.x, this.y + other.y);
  }
  self(): this {
    return this;
  }
  get scaled(): number {
    return this.length * this.#scale;
  }
  static unit(): Point {
    return new Point(1, 0);
  }
}

type Shape = { kind: "circle"; r: number } | { kind: "rect"; w: number; h: number };
const area = (it: Shape): number => {
  switch (it.kind) {
    case "circle":
      return it.r * it.r * 3;
    case "rect":
      return it.w * it.h;
  }
};

interface Flags {
  on: boolean;
  level?: number;
}
const describe = (it: Flags): string => `${it.on} ${it.level} ${it.level === undefined}`;

function matching({ low, high }: { low?: number; high?: number } = {}): string {
  return `${low} ${high}`;
}

function* corners(): Generator<{ left: number; top: number }> {
  for (let i = 0; i < 3; i++) yield { left: i, top: -i };
}

async function later(value: number): Promise<{ value: number }> {
  await null;
  return { value };
}

const pair = (a: number, b: number): [number, number] => (a < b ? [a, b] : [b, a]);

class Box {
  constructor(public low: Vec, public high: Vec, public best?: Vec) {}
  widen(it: Vec) {
    this.high = { x: Math.max(this.high.x, it.x), y: Math.max(this.high.y, it.y), z: it.z };
    this.best ??= it;
  }
}

// With one text, or others of them inside.
interface Token {
  kind: "word" | "number" | "end";
  text: string;
  at: number;
}
function* tokens(text: string): Generator<Token> {
  for (const it of text.matchAll(/\w+/g)) {
    yield { kind: /^\d/.test(it[0]) ? "number" : "word", text: it[0], at: it.index };
  }
  yield { kind: "end", text: "", at: text.length };
}
interface Range {
  start: { line: number; column: number };
  end: { line: number; column: number } | undefined;
}
const rangeOf = (line: number, length?: number): Range => ({
  start: { line, column: 0 },
  end: length === undefined ? undefined : { line, column: length },
});
class Label {
  constructor(readonly name: string, readonly weight: number) {}
  heavier(by: number) {
    return new Label(`${this.name}+`, this.weight + by);
  }
}
interface Named {
  first: string;
  last?: string;
}

// What tells copies apart.
interface Changed {
  count: number;
}
const bump = (it: Changed) => {
  it.count++;
};
class Counter {
  count = 0;
  up() {
    this.count += 1;
    return this;
  }
}
interface Compared {
  id: number;
}
class Registered {
  static last: Registered | undefined;
  id: number;
  constructor(id: number) {
    this.id = id;
    Registered.last = this;
    this.id = id + 1;
  }
}
class Swapped {
  a = 1;
  b = 2;
}
interface Key {
  code: number;
}
interface Listed {
  n: number;
}
interface Chosen {
  n: number;
}
interface Assigned {
  a: number;
  b: number;
}

export async function main() {
  console.log(sums());
  console.log(latest === null, (latest as Vec | null)?.x);
  const all: Vec[] = [ORIGIN, { x: 3, y: 4, z: 5 }];
  console.log(find(all, 3)?.y, find(all, 8)?.y ?? "none", find(all, 8) === undefined);
  console.log(parse("1,2,3")?.z, parse("1,2") === null, parse("1,NaN,3")?.y);

  let p = Point.unit();
  for (let i = 0; i < 4; i++) p = p.plus(new Point(i, 1)).self();
  console.log(p.x, p.y, p.length, p.scaled, p instanceof Point);
  const shapes: Shape[] = [{ kind: "circle", r: 2 }, { kind: "rect", w: 2, h: 5 }];
  console.log(shapes.map(area).join(), shapes.map((it) => it.kind).join());
  console.log(describe({ on: true }), describe({ on: false, level: 0 }));
  console.log(matching(), matching({ low: 1 }), matching({ low: 1, high: 2 }));
  const maybe = find([ORIGIN], 5);
  console.log(undefined === maybe, null == maybe, maybe !== null, undefined !== find([ORIGIN], 0));
  let left = 0;
  for (const it of corners()) left += it.left * 10 + it.top;
  console.log(left, (await later(4)).value);
  const [low, high] = pair(5, 2);
  console.log(low, high, pair(1, 2).length, [...pair(8, 7)].join());

  const box = new Box(ORIGIN, { x: 1, y: 1, z: 1 });
  box.widen({ x: 0, y: 9, z: 7 });
  box.widen({ x: 5, y: 0, z: 8 });
  console.log(box.low.x, box.high.x, box.high.y, box.high.z, box.best?.z);
  const named = new Map<string, Vec>([["a", ORIGIN]]);
  named.set("b", { x: 1, y: 2, z: 3 });
  console.log(named.get("b")?.z, named.get("c")?.z, [...named.values()].length);
  const nested = { at: { x: 1, y: 2, z: 3 } as Vec, name: "n" };
  const moved = { ...nested, at: add(nested.at, ORIGIN) };
  console.log(moved.at.z, nested.at.x, moved.name);
  const holder: { it: Vec | null | undefined } = { it: undefined };
  const kinds = [holder.it === undefined, holder.it == null];
  holder.it = null;
  kinds.push(holder.it === null);
  holder.it = ORIGIN;
  kinds.push(holder.it !== null, !!holder.it);
  console.log(kinds.join());
  const captured: Vec = { x: 1, y: 1, z: 1 };
  const reads = [1, 2].map((k) => () => captured.x + k);
  console.log(reads.map((it) => it()).join());

  const found = [...tokens("one 2 three")];
  console.log(found.map((it) => `${it.kind}:${it.text}@${it.at}`).join(" "));
  const words = found.filter((it) => it.kind === "word").sort((a, b) => (a.text < b.text ? 1 : -1));
  console.log(words[0]!.text, words.length, words.find((it) => it.text === "none")?.at);
  const ranges = [rangeOf(1), rangeOf(2, 5), { ...rangeOf(3, 1), start: { line: 9, column: 9 } }];
  console.log(ranges.map((it) => `${it.start.line},${it.end?.column}`).join(" "));
  const label = new Label("a", 1).heavier(2).heavier(3);
  console.log(label.name, label.weight);
  const people: Named[] = [{ first: "A" }, { first: "B", last: "C" }];
  console.log(people.map(({ first, last = "?" }) => first + last).join());

  const changed: Changed = { count: 1 };
  const same = changed;
  bump(same);
  console.log(changed.count);
  const counter = new Counter();
  counter.up().up();
  console.log(counter.count);
  const one: Compared = { id: 1 };
  const two: Compared = { id: 1 };
  const again = one;
  console.log(one === two, one === again, one != two);
  const registered = new Registered(5);
  console.log(registered.id, Registered.last?.id);
  const swapped = new Swapped();
  const alias = swapped;
  [swapped.a, swapped.b] = [swapped.b, swapped.a];
  console.log(alias.a, alias.b);
  const keys = new Map<Key, string>();
  const key: Key = { code: 1 };
  keys.set(key, "first");
  keys.set({ code: 1 }, "second");
  console.log(keys.size, keys.get(key), keys.get({ code: 1 }));
  const listed: Listed[] = [{ n: 1 }, { n: 1 }];
  console.log(listed.indexOf(listed[1]!), listed.includes({ n: 1 }));
  const chosen: Chosen[] = [{ n: 1 }, { n: 1 }];
  switch (chosen[1]) {
    case chosen[0]:
      console.log("first");
      break;
    case chosen[1]:
      console.log("second");
      break;
  }
  const target: Assigned = { a: 1, b: 2 };
  const other = target;
  Object.assign(target, { b: 3 });
  console.log(other.a, other.b);
  console.log({ n: 1, ok: true }, JSON.stringify({ a: 1 }));
}
