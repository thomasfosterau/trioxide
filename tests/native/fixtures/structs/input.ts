// Instances of classes whose uses are all known are Rust structs. Those of the classes at the end
// are not, because of one use each.

function attempt(run: () => unknown): void {
  try {
    console.log('returned', run());
  } catch (error) {
    console.log(String(error));
  }
}

class Tree {
  left: Tree | null = null;
  right: Tree | null = null;
  size = 1;
  constructor(
    public key: number,
    public label: string,
  ) {}
  insert(key: number, label: string): Tree {
    if (key < this.key) {
      if (this.left) return this.left.insert(key, label);
      this.size++;
      return (this.left = new Tree(key, label));
    }
    if (this.right) return this.right.insert(key, label);
    this.size += 1;
    return (this.right = new Tree(key, label));
  }
  find(key: number): Tree | undefined {
    let node: Tree | null = this;
    while (node && node.key !== key) node = key < node.key ? node.left : node.right;
    return node ?? undefined;
  }
  depth(): number {
    return 1 + Math.max(this.left?.depth() ?? 0, this.right?.depth() ?? 0);
  }
}

function sum(tree: Tree | null): number {
  return tree === null ? 0 : tree.key + sum(tree.left) + sum(tree.right);
}

function trees(): void {
  const root = new Tree(50, 'root');
  for (let i = 0; i < 100; i++) root.insert((i * 37) % 101, `n${i}`);
  const found = root.find(33);
  console.log(sum(root), sum(null), root.depth(), root.size, found?.label, found !== undefined);
  console.log(root.find(1000) === undefined, root.find(1000) == null, root.find(7) != null);
  console.log(root.find(7)!.label, root.find(8)?.left?.label, root.find(1000)?.left?.label);
  attempt(() => new Tree(1, 'a').find(2)!.label);
  attempt(() => (new Tree(1, 'a').find(2)!.label = 'x'));
  attempt(() => new Tree(1, 'a').find(2)!.insert(1, 'b').label);
  attempt(() => new Tree(1, 'a').left!.size++);
  attempt(() => new Tree(1, 'a').left!.right!.key);
}

class Node {
  next: Node | null = null;
  previous: Node | null = null;
  constructor(readonly value: number) {}
}

class List {
  head: Node | null = null;
  tail: Node | null = null;
  length = 0;
  push(value: number): Node {
    const node = new Node(value);
    if (this.tail === null) {
      this.head = this.tail = node;
    } else {
      node.previous = this.tail;
      this.tail.next = node;
      this.tail = node;
    }
    this.length++;
    return node;
  }
  remove(node: Node): void {
    if (node.previous) node.previous.next = node.next;
    else this.head = node.next;
    if (node.next) node.next.previous = node.previous;
    else this.tail = node.previous;
    node.next = node.previous = null;
    this.length--;
  }
  total(): number {
    let total = 0;
    for (let node = this.head; node !== null; node = node.next) total += node.value;
    return total;
  }
}

// Every node is in a cycle with the next, and all of them die at once.
function lists(): void {
  let checksum = 0;
  for (let round = 0; round < 50; round++) {
    const list = new List();
    let middle: Node | undefined;
    for (let i = 0; i < 100; i++) {
      const node = list.push(i + round);
      if (i === 50) middle = node;
    }
    if (middle) list.remove(middle);
    if (list.head) list.remove(list.head);
    checksum += list.total() + list.length;
  }
  console.log(checksum);
}

// So long that dropping it link by link, one inside the other, would overflow the stack.
class Link {
  constructor(
    readonly value: number,
    readonly rest: Link | undefined,
  ) {}
}

function chain(length: number): Link | undefined {
  let link: Link | undefined;
  for (let i = 0; i < length; i++) link = new Link(i, link);
  return link;
}

function chains(): void {
  let link = chain(300_000);
  let total = 0;
  while (link) {
    total += link.value;
    link = link.rest;
  }
  const kept = chain(300_000);
  console.log(total, kept?.value, kept?.rest?.value, chain(0) === undefined);
}

// What fields hold before they are given a value.
class Early {
  first: number;
  second: string | undefined;
  third: number | undefined;
  seen: string;
  constructor(value: number) {
    this.seen = `${this.first} ${this.second} ${this.third}`;
    this.first = value;
    this.second = `${this.first}`;
  }
  describe(): string {
    return `${this.seen} ${this.first} ${this.second} ${this.third}`;
  }
}

function early(): void {
  const early = new Early(4);
  console.log(early.describe());
  early.third = 2;
  early.third += 5;
  console.log(early.describe(), typeof early.third);
}

// Fields are given their values in order, with side effects between them.
const log: string[] = [];

function note(name: string, value: number): number {
  log.push(`${name}=${value}`);
  return value;
}

class Ordered {
  a = note('a', 1);
  b = note('b', this.a + 1);
  sum: number;
  other: Ordered | null = null;
  constructor(c: number) {
    this.sum = note('sum', this.a + this.b + c);
  }
  self(name: string): Ordered {
    log.push(name);
    return this;
  }
  add(x: number, y: number): number {
    return this.sum + x * y;
  }
}

function ordered(): void {
  const it = new Ordered(note('argument', 10));
  it.self('target').sum = it.self('value').add(note('x', 2), note('y', 3));
  it.self('compound').sum += note('added', 1);
  console.log(it.self('update').sum++, --it.self('prefix').sum);
  it.other = it.self('this');
  it.other.other = null;
  attempt(() => {
    const lone = new Ordered(0);
    lone.other!.sum = note('evaluated before the error', 1);
  });
  attempt(() => {
    const lone = new Ordered(0);
    return lone.other!.add(note('not evaluated', 1), 2);
  });
  console.log(it.sum, it.other === null, log.join(' '));
}

// Conditions and logical operators with instances.
class Flag {
  other: Flag | null | undefined;
  constructor(readonly name: string) {}
}

function pick(a: Flag | null, b: Flag | null | undefined): Flag | null | undefined {
  return a ?? b;
}

function either(a: Flag | null, b: Flag | null): Flag | null {
  return a || b;
}

function both(a: Flag | null | undefined, b: Flag): Flag | null | undefined {
  return a && b;
}

function describe(flag: Flag | null | undefined): string {
  if (flag === undefined) return 'undefined';
  if (flag === null) return 'null';
  return flag.name;
}

function logic(): void {
  const a = new Flag('a');
  const b = new Flag('b');
  console.log(describe(pick(a, b)), describe(pick(null, b)), describe(pick(null, undefined)));
  console.log(describe(either(a, b)), describe(either(null, b)), describe(either(null, null)));
  console.log(describe(both(a, b)), describe(both(null, b)), describe(both(undefined, b)));
  console.log(a === b, a !== b, a == b, a === a, a != a, !a, !!b, !a.other);
  console.log(a.other === undefined, a.other === null, a.other == null, a.other == undefined);
  a.other = null;
  console.log(a.other === undefined, a.other === null, a.other == null, a.other != undefined);
  a.other = b;
  b.other = a;
  console.log(a.other === b, a.other.other === a, a.other === b.other, describe(b.other.other));
  a.other ??= a;
  console.log(describe(a.other), a.other && b.other ? 'both' : 'not both');
  a.other = null;
  console.log(describe((a.other ??= b)), describe((a.other ||= a)), describe((a.other &&= a)));
  b.other = undefined;
  b.other &&= a;
  console.log(describe(b.other), describe((b.other &&= a)), describe((b.other &&= null)));
  b.other ||= a;
  let chosen: Flag | null = null;
  chosen ??= b.other;
  console.log(describe(b.other), describe(chosen), (chosen &&= null));
  let count = 0;
  let flag: Flag | null | undefined = a;
  do {
    count++;
    flag = count > 5 ? null : flag.other;
  } while (flag);
  console.log(count, describe(flag), (count++, a).name, count);
}

// Recursion through instances that are only kept by the caller.
class Shape {
  inner: Shape | null = null;
  constructor(public area: number) {}
  replace(depth: number): number {
    if (depth === 0) return this.area;
    this.inner = new Shape(this.area + depth);
    const inner = this.inner;
    const area = inner.replace(depth - 1);
    this.inner = null;
    return area + inner.area;
  }
}

function drop(owner: Shape, inner: Shape | null): number {
  // `inner` may be what `owner` held.
  owner.inner = null;
  return inner ? inner.area : -1;
}

function kept(): void {
  const shape = new Shape(3);
  console.log(shape.replace(10), shape.inner === null);
  shape.inner = new Shape(8);
  console.log(drop(shape, shape.inner), drop(shape, shape.inner));
}

// Not structs.
class Printed {
  constructor(public x: number) {}
}
class Listed {
  constructor(public x: number) {}
}
class Captured {
  constructor(public x: number) {}
}
class Counted {
  static count = 0;
  constructor(public x: number) {
    Counted.count++;
  }
}
class Dynamic {
  [key: string]: number;
  x = 1;
  constructor() {}
}
class Deleted {
  x?: number = 1;
}
class Base {
  constructor(public x: number) {}
  name(): string {
    return `base ${this.x}`;
  }
}
class Derived extends Base {
  override name(): string {
    return `derived ${super.name()}`;
  }
}
class Tested {
  constructor(public x: number) {}
}
class Method {
  constructor(public x: number) {}
  get(): number {
    return this.x;
  }
}
class Patched {
  constructor(public x: number) {}
  get(): number {
    return this.x;
  }
}
class Compared {
  constructor(public x: number) {}
}
class Finally {
  next: Finally | null = null;
  constructor(public x: number) {}
  last(): Finally {
    try {
      return this.next ?? this;
    } finally {
      this.x++;
    }
  }
}
class Mixed {
  constructor(public x: number) {}
}

function mixed(which: number): Mixed | number {
  if (which > 5) return mixed(which - 5);
  return which > 0 ? new Mixed(which) : which;
}

function others(): void {
  console.log(new Printed(1));
  const list = [new Listed(1), new Listed(2)];
  console.log(list.length, list[1].x);
  const captured = new Captured(3);
  const increment = () => captured.x++;
  increment();
  increment();
  console.log(captured.x);
  new Counted(1);
  new Counted(2);
  console.log(Counted.count);
  const dynamic = new Dynamic();
  for (const key of ['x', 'y']) dynamic[key] = (dynamic[key] ?? 10) + 1;
  console.log(dynamic.x, dynamic.y, Object.keys(dynamic));
  const deleted = new Deleted();
  delete deleted.x;
  console.log('x' in deleted, deleted.x);
  const base: Base = list.length > 1 ? new Derived(1) : new Base(2);
  console.log(base.name());
  const tested = new Tested(1);
  console.log(tested instanceof Tested, typeof tested);
  const method = new Method(5);
  console.log(method.get === new Method(6).get, method.get());
  Patched.prototype.get = function (this: Patched) {
    return -this.x;
  };
  console.log(new Patched(5).get());
  const compared = new Compared(1);
  console.log((compared as unknown) === 1, `${compared}`, compared.hasOwnProperty('x'));
  const last = new Finally(1);
  last.next = new Finally(5);
  console.log(last.last().x, last.x, last.next.last().x);
  const one = mixed(11);
  console.log(typeof one === 'number' ? one : one.x, mixed(-1));
}

function beforeDeclaration(): void {
  attempt(() => makeLate().x);
}

function makeLate(): Late {
  return new Late(1);
}

beforeDeclaration();

class Late {
  constructor(public x: number) {}
}

export function main(): void {
  trees();
  lists();
  chains();
  early();
  ordered();
  logic();
  kept();
  others();
  beforeDeclaration();
}
