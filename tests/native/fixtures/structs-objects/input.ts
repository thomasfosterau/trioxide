// Object literals whose objects can be Rust structs, and uses that keep them objects.

interface Point {
  x: number;
  y: number;
  label?: string;
}

function point(x: number, y: number): Point {
  return { x, y };
}

function labelled(x: number, label: string): Point {
  console.log('making', label);
  return { label, y: x + 1, x };
}

function add(a: Point, b: Point): Point {
  return { x: a.x + b.x, y: a.y + b.y };
}

function describe(it: Point | undefined): string {
  return it ? `${it.x},${it.y},${it.label}` : 'none';
}

// Linked, with classes and lists.
interface Node {
  value: number;
  next: Node | null;
  owner: Owner;
}

class Owner {
  first: Node | null = null;
  count = 0;
  add(value: number): Node {
    const node: Node = { value, next: this.first, owner: this };
    this.first = node;
    this.count++;
    return node;
  }
}

function linked(): void {
  const owner = new Owner();
  for (let i = 0; i < 5; i++) owner.add(i * i);
  let sum = 0;
  for (let node = owner.first; node !== null; node = node.next) sum += node.value;
  console.log(sum, owner.count, owner.first?.owner === owner, owner.first?.next?.value);
}

// Values are evaluated in the order of the literal, whatever that of the others is.
function trace(text: string): string {
  console.log(text);
  return text;
}

function ordered(flag: boolean): string {
  const pair = flag ? { a: trace('a'), b: trace('b') } : { b: trace('b2'), a: trace('a2'), c: 1 };
  return pair.a + pair.b;
}

// Queues of objects.
function queue(): void {
  const jobs = [{ id: 1, priority: 3 }];
  for (let i = 2; i < 6; i++) jobs.push({ priority: 10 - i, id: i });
  let best = jobs[0];
  for (const job of jobs) if (job.priority > best.priority) best = job;
  const last = jobs.pop();
  console.log(best.id, last?.id, jobs.length, jobs[9]?.id);
}

// Held by closures and at the top level, and containing functions.
const state = { count: 0, last: 'none', step: () => 2 };

function counter(): () => number {
  const own = { count: 10 };
  return () => {
    own.count += 1;
    state.count++;
    state.last = `own ${own.count}`;
    return own.count;
  };
}

// Cycles.
function cycle(): number {
  const a: { id: number; other: unknown; peer: any } = { id: 1, other: null, peer: null };
  const b = { id: 2, other: null, peer: a };
  a.peer = b;
  return a.peer.peer.id + a.peer.id;
}

// These stay objects.
function kept(): void {
  const printed = { a: 1, b: { c: 2 } };
  console.log(printed, JSON.stringify(printed));
  const grown: Record<string, number> = { a: 1 };
  grown.b = 2;
  grown['c'] = 3;
  console.log(Object.keys(grown).join());
  const called = {
    n: 5,
    get() {
      return this.n;
    },
  };
  console.log(called.get());
  const inherited = { a: 1 };
  console.log(typeof inherited.toString, 'a' in inherited);
  const { x, ...rest } = { x: 1, y: 2, z: 3 };
  console.log(x, rest);
  const prototype = { __proto__: { up: 1 }, own: 2 } as any;
  console.log(prototype.up, prototype.own);
  const missing = { a: 1 } as any;
  console.log(missing.nothing);
}

function throws(it: Point | null): void {
  try {
    console.log(it!.x);
  } catch (error) {
    console.log(String(error));
  }
  try {
    it!.x = 1;
  } catch (error) {
    console.log(String(error));
  }
}

export function main(): void {
  const sum = add(point(1, 2), labelled(3, 'three'));
  console.log(describe(sum), describe(labelled(5, 'five')), describe(undefined));
  sum.label = 'sum';
  sum.x *= 2;
  sum.y--;
  console.log(describe(sum), sum === sum, sum === point(8, 5));
  linked();
  console.log(ordered(true), ordered(false));
  queue();
  const next = counter();
  next();
  console.log(next(), state.count, state.last, state.step.name);
  const step = state.step;
  console.log(step());
  console.log(cycle());
  kept();
  throws(null);
}
