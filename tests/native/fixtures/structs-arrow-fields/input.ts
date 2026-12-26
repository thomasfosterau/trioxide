// Fields that hold functions which use `this`, also before the instance has all its fields.

class Counter {
  increment = (by: number) => {
    this.count += by;
    return this.count;
  };
  count = 1;
  label = 'counter';
}

class Queue {
  push = (value: number) => {
    this.#items.push(value);
    this.#sum += value;
    return this;
  };
  average = () => (this.#items.length > 0 ? this.#sum / this.#items.length : 0);
  #items: number[] = [];
  #sum = 0;
}

/** What an instance looked like when something could first see it. */
const seen: string[] = [];

function look(run: () => unknown): string {
  try {
    return String(run());
  } catch (error) {
    return (error as Error).name;
  }
}

/** Reads the function, and so everything, too early. */
class Early {
  late: number;
  read: () => unknown;
  constructor() {
    this.read = () => this.late;
    seen.push(look(this.read), Object.keys(this).join());
    this.late = 1;
  }
}

/** The same through a second field that holds it. */
class Shared {
  late: number;
  first: () => unknown;
  second: () => unknown;
  constructor() {
    this.first = this.second = () => this.late;
    seen.push(look(this.first));
    this.late = 2;
  }
}

/** The same through a function that only uses a field which later gets the function. */
class Replaced {
  late: number;
  inner: () => unknown;
  outer: () => unknown;
  constructor() {
    this.inner = () => 'nothing';
    this.outer = () => this.inner();
    this.inner = () => this.late;
    seen.push(look(this.outer));
    this.late = 3;
  }
}

/** The same through a list, which isn't the field itself. */
class Listed {
  late: number;
  all: (() => unknown)[];
  constructor() {
    this.all = [() => this.late];
    seen.push(look(this.all[0]!));
    this.late = 4;
  }
}

class Hidden {
  peek = () => look(() => this.#value);
  early = this.peek();
  #value = 5;
  now = this.peek();
}

/** An API whose functions are all fields, more than one that comes later. */
class Api {
  options: { name: string };
  a = () => this.b() + 1;
  b = () => this.c() + 1;
  c = () => this.d() + 1;
  d = () => this.e() + 1;
  e = () => this.f() + 1;
  f = () => this.g() + 1;
  g = () => this.h() + 1;
  h = () => this.i() + 1;
  i = () => this.j() + 1;
  j = () => this.k() + 1;
  k = () => this.l() + 1;
  l = () => this.m() + 1;
  m = () => this.n() + 1;
  n = () => this.o() + 1;
  o = () => this.p() + 1;
  p = () => this.q() + 1;
  q = () => this.start;
  start: number;
  submitted?: boolean;
  constructor(name: string) {
    this.options = { name };
    this.start = name.length;
  }
  submit() {
    this.submitted = true;
  }
}

class Child extends Counter {
  twice = (by: number) => this.increment(by) + this.increment(by);
  extra = this.count;
}

function describe(value: unknown): string {
  const object = value as Record<string, unknown>;
  return Object.keys(object)
    .map((key) => (typeof object[key] === 'function' ? `${key}()` : `${key}=${JSON.stringify(object[key])}`))
    .join(' ');
}

export function main(): string {
  const lines: string[] = [];
  const counter = new Counter();
  const { increment } = counter;
  increment(2);
  lines.push(`${counter.increment(3)} ${increment === counter.increment} ${describe(counter)}`);
  const queue = new Queue().push(1).push(2).push(6);
  lines.push(`${queue.average()} ${new Queue().average()} ${describe(queue)}`);
  lines.push(`${new Early().read()} ${new Shared().second()} ${new Replaced().outer()} ${new Listed().all[0]!()}`);
  lines.push(seen.join(' '));
  const hidden = new Hidden();
  lines.push(`${hidden.early} ${hidden.now}`);
  const api = new Api('four');
  lines.push(`${api.a()} ${describe(api)}`);
  api.submit();
  lines.push(describe(api));
  const child = new Child();
  lines.push(`${child.twice(2)} ${child.extra} ${describe(child)}`);
  counter.increment = (by) => by * 100;
  lines.push(`${counter.increment(3)} ${increment(1)}`);
  return lines.join('\n');
}
