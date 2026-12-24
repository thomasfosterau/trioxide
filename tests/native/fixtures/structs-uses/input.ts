// Every way to use an instance, one class for each. Where a class can't be a struct because of
// it, the result has to be the same.

class A {
  constructor(
    public x: number,
    public next: A | null = null,
  ) {}
}
function assignedInConditions(): void {
  let head: A | null = null;
  for (let i = 0; i < 5; i++) head = new A(i, head);
  let node: A | null = head;
  let total = 0;
  let step: A | null;
  while ((step = node)) {
    total += step.x;
    node = step.next;
  }
  if ((node = head) && node.x > 3) total += 100;
  console.log(total, (node = null), node === null);
}

class B {
  x = 1;
  y = 2;
  other: B | null = null;
}
function patterns(): void {
  const b = new B();
  [b.x, b.y] = [b.y, b.x];
  console.log(b.x, b.y);
  ({ first: b.x, second: b.y } = { first: 7, second: 8 });
  for (b.x of [1, 2, 3]) b.y += b.x;
  for (const { x } of [b]) console.log(x, b.y);
  b.x = b.y = 3;
  console.log(b.x, b.y);
}

class C {
  x = 1;
  other: C | null = null;
}
function chained(): void {
  const c = new C();
  const d = (c.other = new C());
  c.x = d.x = d.x + 4;
  const { x } = d;
  console.log(c.x, c.other.x, x, (c.x, d).x, (c.x > 1 ? c : d) === c);
}

class D {
  constructor(public x: number) {}
}
function reassigned(d: D, count: number): number {
  if (count === 0) return d.x;
  d = new D(d.x * 2);
  return reassigned(d, count - 1) + d.x;
}
function inTry(fails: boolean): number {
  let d = new D(1);
  try {
    d = new D(2);
    if (fails) throw new Error('failed');
    d.x++;
    d = new D(d.x + 10);
  } catch {
    d.x += 50;
  } finally {
    d.x *= 2;
  }
  return d.x;
}

class E {
  constructor(public x: number) {}
}
function thrown(): void {
  try {
    throw new E(4);
  } catch (error) {
    console.log((error as E).x, error instanceof E);
  }
}

class F {
  x = 1;
  y: string | undefined = 'why';
}
function enumerated(): void {
  const f = new F();
  const keys: string[] = [];
  for (const key in f) keys.push(key);
  console.log(keys, { ...f }, JSON.stringify(f), 'x' in f);
}

class G {
  x = 1;
  constructor(other?: G) {
    if (other) return other;
    this.x = 9;
  }
}
function returned(): void {
  const g = new G();
  const same = new G(g);
  same.x++;
  console.log(g.x, same === g);
}

class H {
  total = 0;
  add(...values: number[]): number {
    for (const value of values) this.total += value;
    return this.total;
  }
  count(): number {
    return arguments.length;
  }
  half(by = 2, scale: number = by * 10): number {
    return (this.total / by) * scale;
  }
}
function parameters(): void {
  const h = new H();
  h.add(1, 2, 3);
  h.add();
  console.log(h.total, (h.count as (...all: number[]) => number)(1, 2), h.half(), h.half(3), h.half(3, 1));
}

class I {
  constructor(public x: number) {}
  scaled(by: number, offset?: number): number {
    return this.x * by + (offset ?? 0);
  }
}
function missing(): void {
  const i = new I(3);
  console.log(i.scaled(2), i.scaled(2, 1), i.scaled(2, undefined));
}

class J {
  x: number | string = 1;
  list: number[] = [];
  map = new Map<string, number>();
  callback: (() => number) | null = null;
}
function values(): void {
  const j = new J();
  j.x = 'text';
  j.list.push(1, 2);
  j.map.set('a', j.list.length);
  const list = j.list;
  j.callback = () => list.length * 2;
  console.log(j.x, j.list, j.map.get('a'), j.callback(), j.callback?.());
  j.callback = null;
  console.log((j.callback as null | (() => number))?.());
}

class K {
  constructor(public x: number) {}
}
function* generated(): Generator<number> {
  const k = new K(1);
  while (k.x < 4) yield k.x++;
}
async function awaited(): Promise<number> {
  const k = new K(5);
  k.x += await Promise.resolve(2);
  await null;
  return k.x;
}

class L {
  constructor(public x: number) {}
}
function switched(l: L | null, m: L): string {
  switch (l) {
    case m:
      return 'same';
    case null:
      return 'null';
    default:
      return 'other';
  }
}

class M {
  value = 0;
  child: M | undefined;
  grow(depth: number): this {
    if (depth > 0) {
      this.child = new M();
      this.child.value = this.value + 1;
      this.child.grow(depth - 1);
    }
    return this;
  }
  sum(): number {
    return this.value + (this.child ? this.child.sum() : 0);
  }
}

// Both classes refer to the other, so instances of both are in one cycle.
class Parent {
  child: Child | null = null;
  constructor(public id: number) {}
}
class Child {
  parent: Parent;
  constructor(parent: Parent) {
    this.parent = parent;
    parent.child = this;
  }
}
function families(): void {
  let sum = 0;
  for (let i = 0; i < 5000; i++) {
    const parent = new Parent(i);
    new Child(parent);
    sum += parent.child!.parent.child!.parent.id;
  }
  console.log(sum);
}

class Unread {
  constructor(public x: number) {
    console.log('constructed', x);
  }
}
class Never {
  x = console.log('not constructed');
}

function nested(): number {
  class Inner {
    constructor(public x: number) {}
  }
  const inner = new Inner(5);
  inner.x++;
  return inner.x;
}

class Nan {
  x = NaN;
  y = -0;
  z = 0;
  flag = false;
}
function numbers(): void {
  const n = new Nan();
  console.log(n.x === n.x, Object.is(n.y, -0), n.y === n.z, !n.flag, `${n.x} ${n.y}`);
  n.flag ||= n.z === 0;
  n.z ||= 5;
  n.z &&= n.z + 1;
  n.z **= 2;
  n.z |= 1;
  console.log(n.flag, n.z, n.z++ + ++n.z, typeof n.flag);
}

function deep(d: D | null, count: number): number {
  return count > 0 ? deep(new D(count), count - 1) : (d?.x ?? -1);
}

class V {
  next: V | null = null;
  constructor(public x: number) {}
}
function hoisted(count: number): number {
  let before: V | null = null;
  var first = new V(1);
  for (var node: V | null = first; count > 0; count--) {
    before = node;
    node!.next = new V(node!.x + 1);
    node = node!.next;
  }
  try {
    first = first.next!;
  } finally {
    node = null;
  }
  return first.x + (before ? before.x : 0) + (node === null ? 100 : 0);
}
class W {
  next: W | null = null;
  constructor(public x: number) {}
}
function redeclared(v: W): number {
  var v = v;
  var other = v.next;
  other = new W(8);
  return v.x + other.x;
}

class X {
  next: X | null = null;
  constructor(public x: number) {}
}
function placed(which: number): number {
  let result = 0;
  switch (which) {
    case 0:
      let x = new X(1);
      result += x.x;
      x = new X(20);
      x.next = x;
      result += x.next.x;
      break;
    default: {
      const x = new X(300);
      result += x.x;
    }
  }
  outer: for (const x = new X(0), end = new X(3); x.x < end.x; x.x++) {
    let inner = x.x > 1 ? new X(x.x) : null;
    while (inner) {
      result += inner.x * 1000;
      if (inner.x > 1) continue outer;
      inner = inner.next;
    }
  }
  const nested = (): number => {
    let x: X | undefined;
    if (which > 1) x = new X(which);
    return x ? x.x : -1;
  };
  return result + nested();
}
async function suspended(): Promise<number> {
  var x = new X(1);
  for (let i = 0; i < 3; i++) {
    let y = new X(i);
    await null;
    y.next = x;
    x = y;
    await null;
  }
  let sum = 0;
  for (let node: X | null = x; node; node = node.next) sum = sum * 10 + node.x;
  return sum;
}

// One variable, field and result with instances of several classes.
class Cat {
  sound = 'meow';
}
class Dog {
  sound = 'woof';
}
class Owner {
  pet: Cat | Dog = new Cat();
}
function either(isCat: boolean): Cat | Dog {
  if (isCat) return new Cat();
  return new Dog();
}
function mixed(): void {
  const owner = new Owner();
  let pet: Cat | Dog | null = owner.pet;
  pet = new Dog();
  owner.pet = pet;
  owner.pet = new Cat();
  console.log(pet.sound, owner.pet.sound, either(true).sound, either(false).sound);
}

export async function main(): Promise<void> {
  mixed();
  assignedInConditions();
  patterns();
  chained();
  console.log(reassigned(new D(1), 4), inTry(false), inTry(true), deep(null, 10), deep(null, 0));
  thrown();
  enumerated();
  returned();
  parameters();
  missing();
  values();
  console.log([...generated()], await awaited());
  const l = new L(1);
  console.log(switched(l, l), switched(null, l), switched(new L(1), l));
  console.log(new M().grow(10).sum());
  families();
  new Unread(1);
  void new Unread(2);
  console.log(typeof Never, nested());
  numbers();
  console.log(hoisted(5), redeclared(new W(2)), redeclared(new W(3)));
  console.log(placed(0), placed(2), await suspended());
}
