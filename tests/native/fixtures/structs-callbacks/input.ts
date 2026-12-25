// Functions passed to the methods of arrays that the compiler follows, which become closures.
function log(...values: unknown[]): void {
  console.log(...values);
}

function show(numbers: number[]): string {
  return `${numbers.length}: ${numbers.join(" ")}`;
}

class Point {
  constructor(
    public x: number,
    public y: number,
  ) {}

  norm(): number {
    return this.x * this.x + this.y * this.y;
  }
}

class Shape {
  points: Point[] = [];
  scale = 2;

  add(x: number, y: number): this {
    this.points.push(new Point(x, y));
    return this;
  }

  // Uses the `this` around it.
  scaled(): number {
    return this.points.reduce((sum, point) => sum + point.norm() * this.scale, 0);
  }

  widest(): Point | undefined {
    let best: Point | undefined;
    this.points.forEach((point) => {
      if (best === undefined || point.x > best.x) best = point;
    });
    return best;
  }

  clear(): number {
    let seen = 0;
    this.points.forEach(() => {
      this.points = [];
      seen++;
    });
    return seen;
  }
}

let loose: Loose[] = [];

function change(list: Loose[]): void {
  if (list.length > 9) return;
  loose = list;
  log(loose.length, loose.some((own) => own.d === 1));
}

/** Its fields aren't known when it is compiled, but its methods are. */
class Loose {
  [name: string]: unknown;

  constructor(names: string[]) {
    for (const name of names) this[name] = name.length;
  }

  enter(): this {
    if (!loose.includes(this)) change([...loose, this]);
    return this;
  }

  leave(): this {
    change(loose.filter((own) => own !== this));
    return this;
  }
}

function around(): void {
  const first = new Loose(["a", "bc"]).enter();
  const second = new Loose(["d"]).enter();
  first.leave();
  log(loose[0] === second);
}

function instances(): void {
  const shape = new Shape().add(3, 1).add(1, 2).add(2, 2);
  log(shape.scaled(), shape.widest()?.x);
  if (shape.points.some((point) => point.y === 1)) log("some");
  if (!shape.points.every((point) => point.y === 1)) log("not every");
  shape.points.sort((a, b) => a.x - b.x);
  log(shape.points[0].x, shape.points[1].x, shape.points[2].x);
  const found = shape.points.find((point) => point.x > 1);
  log(found?.y, shape.points.find((point) => point.x > 9)?.y);
  log(shape.points.findIndex((point) => point === found));
  const kept = shape.points.filter((point) => point.y === 2);
  kept[0].x = 10;
  log(kept.length, shape.points[0].x);
  const moved = shape.points.map((point, index) => new Point(point.x + index, point.y));
  log(moved[2].x, moved.length, moved[0] === shape.points[0]);
  const last = shape.points.reduce((a, b) => (a.x > b.x ? a : b));
  log(last.x);
  log(shape.clear(), shape.points.length);
}

function numbers(): void {
  const all: number[] = [];
  for (let index = 0; index < 25; index++) all.push((index * 7) % 25);
  log(show(all.slice().sort((a, b) => a - b)));
  log(show(all.slice().sort((a, b) => b - a)));
  // Not consistent, but the same each time.
  log(all.slice().sort(() => 0)[3]);
  let total = 0;
  all.forEach((value, index) => {
    if (index % 2 === 0) return;
    total += value;
  });
  log(total);
  log(all.reduce((a, b) => Math.max(a, b)), all.reduce((text, value) => text + value, ""));
  log(show(all.filter((value) => value % 5 === 0)));
  log(show(all.filter((value) => value & 1).map((value) => value * 2)));
  // Others than numbers.
  log(all.filter((value) => value < 3).map((value) => `n${value}`));
  log(all.slice(0, 3).map((value) => value > 5));
  log(all.find((value) => value > 100), all.findIndex((value) => value > 100));
  if (all.some(function (value) { return value === 24; })) log("function");
  const nested = all.filter((value) => [1, 2, 3].some((other) => other === value));
  log(show(nested));
  const functions = [1, 2, 3].map((value) => () => value * total);
  log(functions.map((it) => it()));
}

function holes(): void {
  const some = new Array(5);
  some[1] = 4;
  some[3] = 2;
  let seen = 0;
  some.forEach((_, index) => (seen = seen * 10 + index));
  log(seen);
  log(some.find((value) => value === undefined), some.findIndex((value) => value === undefined));
  const doubled = some.map((value) => value * 2);
  log(doubled.length, 0 in doubled, 1 in doubled, 4 in doubled, doubled[3]);
  log(some.map((value) => String(value)));
  some.sort((a, b) => a - b);
  log(0 in some, 1 in some, 2 in some, 3 in some, some.length, some[0], some[1]);
  const missing: (number | undefined)[] = [3, undefined, 1];
  missing.sort((a, b) => a! - b!);
  log(missing[0], missing[1], missing[2]);
}

function changes(): void {
  let list = [1, 2, 3, 4];
  // Those that are added aren't seen, and those that are gone neither.
  list.forEach((value) => {
    if (value < 3) list.push(value + 10);
  });
  log(show(list));
  let count = 0;
  list.forEach(() => {
    count++;
    list.pop();
  });
  log(count, list.length);
  list = [1, 2, 3];
  const before = list.filter((value) => {
    list = [value];
    return true;
  });
  log(show(before), show(list));
  let sum = 1;
  sum += [1, 2, 3].reduce((all, value) => {
    sum = 100;
    return all + value;
  }, sum);
  log(sum);
}

function throws(): void {
  const empty: number[] = [];
  empty.push(1);
  empty.pop();
  try {
    log(empty.reduce((a, b) => a + b));
  } catch (error) {
    log(String(error));
  }
  try {
    [1, 2, 3].forEach((value) => {
      if (value === 2) throw new Error(`at ${value}`);
      log(value);
    });
  } catch (error) {
    log(String(error));
  }
  const parsed = [1, 2, 3].map((value) => {
    try {
      if (value === 2) throw new Error("two");
      return value;
    } catch {
      return -1;
    } finally {
      log("finally", value);
    }
  });
  log(parsed[0], parsed[1], parsed[2]);
  let nothing: number[] | undefined;
  if (Date.now() < 0) nothing = [1];
  log(nothing?.some((value) => value > 0));
  try {
    log(nothing!.some((value) => value > 0));
  } catch (error) {
    log(String(error));
  }
  const early = [1, 2].map((value) => {
    if (value === 1) return value;
  });
  log(early[0], early[1]);
}

// A callback that something else calls too stays a function.
function shared(): void {
  const values = new Map([["a", 1], ["b", 2]]);
  values.forEach((value, key) => log(key, value));
  const texts = ["x", "y"];
  log(texts.map((text, index) => text + index), texts.some((text) => text === "y"));
  const all = [1, 2, 3];
  log(all.map((value, index, array) => value * index + array.length));
}

function* generated(limit: number): Generator<number> {
  let last = 0;
  [1, 2, 3].forEach((value) => (last = value * limit));
  yield last;
  yield [1, 2, 3].filter((value) => value < limit).length;
}

async function waited(): Promise<void> {
  const factor = await Promise.resolve(3);
  let sum = 0;
  [1, 2, 3].forEach((value) => {
    sum += value * factor;
  });
  await null;
  log(sum);
}

const weights = [3, 1, 2];
const order = [0, 1, 2].sort((a, b) => weights[a] - weights[b]);

export async function main(): Promise<void> {
  instances();
  around();
  numbers();
  holes();
  changes();
  throws();
  shared();
  log([...generated(3)]);
  await waited();
  log(show(order));
}
