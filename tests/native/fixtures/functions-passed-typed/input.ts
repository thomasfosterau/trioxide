// Functions of known types that are passed to parameters which are only called. They and the
// variables that they change stay on the stack.

type Point = { x: number; y: number };

function each(items: number[], visit: (item: number, index: number) => void): void {
  for (let i = 0; i < items.length; i++) visit(items[i], i);
}

function times(count: number, run: (index: number) => number): number {
  let sum = 0;
  for (let i = 0; i < count; i++) sum += run(i);
  return sum;
}

// Passes it on, once in another function.
function twice(run: (index: number) => number): number {
  return times(2, run) + times(3, (index) => run(index) * 10);
}

function guarded(run: () => string): string {
  try {
    return run();
  } catch (error) {
    return (error as Error).message;
  }
}

function pointed(points: Point[], change: (point: Point, name: string) => boolean): number {
  let count = 0;
  for (const point of points) if (change(point, `p${count}`)) count++;
  return count;
}

// Keeps one that it is given, so those are values.
const kept: ((index: number) => number)[] = [];
function keep(run: (index: number) => number): number {
  kept.push(run);
  return run(0);
}

function recursive(depth: number, run: (depth: number) => number): number {
  return depth === 0 ? run(0) : recursive(depth - 1, (inner) => run(depth) + inner * 2);
}

// Two functions that pass each other closures, one of which uses nothing around it.
function down(depth: number, run: (depth: number) => number): number {
  return depth <= 0 ? run(depth) : up(depth - 1, (it) => run(it) + 1);
}
function up(depth: number, run: (depth: number) => number): number {
  return depth <= 0 ? run(depth) : down(depth - 1, () => depth) + times(2, (it) => run(it));
}
// The same without types.
function untyped(depth: number, run: any): any {
  return depth === 0 ? run(0) : untyped(depth - 1, (it: any) => `${run(depth)}${it}`);
}

class Counter {
  count = 0;
  readonly step: number;
  constructor(step: number) {
    this.step = step;
  }
  all(items: number[]): number {
    each(items, (item) => {
      this.count += item * this.step;
    });
    return this.count;
  }
  // One that is only called, and one that is kept.
  both(items: number[]): () => number {
    each(items, (item) => {
      this.count -= item;
      each(items, () => { this.count += this.step; });
    });
    return () => this.count;
  }
  nextly(n: number): number {
    const next = () => this.count + n;
    n += next();
    return times(2, () => next()) + next();
  }
  with(run: (counter: Counter) => void): Counter {
    run(this);
    return this;
  }
}

class Smaller extends Counter {
  first = 0;
  constructor() {
    let made = 1;
    each([1, 2], (item) => { made += item; });
    super(made);
    each([3, 4], (item) => { this.first += item * this.step; });
  }
}

function changed(n: number): string {
  let total = 0;
  let isOdd = false;
  let last: number | undefined;
  let text = '';
  const items = [n, n + 1, n + 2];
  each(items, (item, index) => {
    total += item * index;
    isOdd = !isOdd;
    last = item;
    text += `${item};`;
  });
  return [total, isOdd, last, text].join(' ');
}

// Loops that make one for each round, of which one is kept.
function loops(n: number): string {
  const made: (() => number)[] = [];
  let sum = 0;
  for (let i = 0; i < n; i++) {
    let own = i * 2;
    sum += times(2, (index) => own++ + index + i);
    made.push(() => i);
    sum += own;
  }
  for (let i = 0; i < n; i++) sum += times(i, () => i);
  return `${sum} ${made.map((it) => it()).join()}`;
}

function nested(n: number): number {
  let sum = 0;
  times(n, (a) => {
    let inner = 0;
    times(n, (b) => {
      inner += a * b;
      sum += 1;
      return 0;
    });
    sum += inner;
    return 0;
  });
  return sum;
}

function add(index: number): number {
  return index + 100;
}

// More arguments than parameters, of which only some do something.
const first = (a: number) => a + 1;
const loose = first as (...all: unknown[]) => number;
function none(this: unknown) {
  return arguments.length;
}

function more(n: number): string {
  const inner = (0, (it: unknown) => `<${it}>`) as (...all: unknown[]) => string;
  const log: string[] = [];
  const note = (text: string) => (log.push(text), text);
  let x = 1;
  const read = [loose(n, 2, x), loose(n, note('second')), loose(x, x++, x), inner(n, x, 'last'), inner(1, note('third'), x)];
  const caught: string[] = [];
  for (const run of [
    () => { inner(1, late); const late = 1; return late; },
    () => { for (const it of inner(1, it)) log.push(it); },
    () => { switch (n) { case 0: let early = 1; break; default: inner(1, early); } },
    () => { const self = inner(1, self); },
  ]) {
    try {
      run();
      caught.push('no error');
    } catch (error) {
      caught.push((error as Error).message);
    }
  }
  const count = none as (...all: unknown[]) => number;
  return [...read, ...log, ...caught, count(1, n, 3), none.call(1)].join(' | ');
}

export function main() {
  console.log(more(5));
  console.log(changed(1), '|', changed(5));
  console.log(times(4, (index) => index * index), twice((index) => index + 1), times(3, add));
  let calls = 0;
  const count = (index: number): number => {
    calls++;
    return index;
  };
  console.log(times(3, count), twice(count), calls);
  console.log(guarded(() => 'fine'), guarded(() => { throw new Error(`no ${calls}`); }));
  const points = [{ x: 1, y: 2 }, { x: 3, y: 4 }];
  let names = '';
  const found = pointed(points, (point, name) => {
    point.x += point.y;
    names += name;
    return point.x > 3;
  });
  console.log(found, names, points.map((it) => `${it.x},${it.y}`).join(' '));
  console.log(keep((index) => index + calls), kept.length);
  calls = 50;
  console.log(kept[0](1), times(2, kept[0]));
  console.log(recursive(4, (depth) => depth + calls));
  console.log(down(5, (depth) => depth + calls), up(4, (depth) => depth - calls));
  console.log(untyped(3, (it: any) => it + calls), untyped(2, (it: any) => `<${it}>`));
  const counter = new Counter(3);
  console.log(counter.all([1, 2, 3]), counter.with((it) => { it.count *= 2; }).count);
  const read = counter.both([1, 2]);
  console.log(read(), counter.nextly(4), counter.all([1]), read());
  const small = new Smaller();
  console.log(small.count, small.first, small.all([5]), small.both([1])());
  console.log(loops(3), nested(4));
  let depth = 0;
  const dive = (index: number): number => (depth++ < 40 ? times(1, (it) => dive(it + index)) : depth);
  console.log(dive(1));
  // One that leaves loops around it, by an exception.
  let seen = 0;
  try {
    each([1, 2, 3], (item) => {
      seen += item;
      if (item === 2) throw new RangeError('enough');
    });
  } catch (error) {
    console.log((error as Error).message, seen);
  }
}
