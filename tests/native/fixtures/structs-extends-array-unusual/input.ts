// Classes that extend `Array` and override its methods, get odd arguments, or can be missing.
class P {
  constructor(readonly n: string, readonly v: number) {}
}
class L extends Array<P> {
  last(): P | undefined { return this[this.length - 1]; }
  sum(): number { return this.reduce((s, it) => s + it.v, 0); }
}
class E extends L {
  override sum(): number { return super.sum() * 10; }
  add(p: P): number { return super.push(p); }
  get size(): number { return super.length; }
}
class Doubling extends Array<number> {
  override push(...items: number[]): number {
    console.log('push', items.length);
    return super.push(...items.map((it) => it * 2));
  }
}
class Seven extends Array<number> {
  override *[Symbol.iterator](): ArrayIterator<number> { yield 7; }
}
class Numbers extends Array<number> {
  constructor(...items: number[]) {
    super(...items);
    Object.setPrototypeOf(this, Numbers.prototype);
  }
  sum(): number { return this.reduce((a, b) => a + b, 0); }
}
class Checked extends Array<P> {
  constructor(items: P[]) {
    super();
    for (const it of items) this.push(it);
  }
}
function attempt(run: () => unknown): void {
  try {
    console.log(run());
  } catch (error) {
    console.log(String(error));
  }
}
function missing(): void {
  const l = new L(new P('a', 1), new P('b', 2), new P('c', 3));
  const m = new Map<string, L>([['x', l]]);
  m.get('x')!.push(new P('d', 4));
  console.log(m.get('x')!.length, m.get('x')![3]!.n, m.get('y')?.length, m.get('y')?.[0]);
  attempt(() => m.get('y')!.length);
  attempt(() => m.get('y')!.push(new P('d', 4)));
  attempt(() => m.get('y')![1]);
  let current = l;
  const next = new L(new P('n', 1));
  console.log(current.push((current = next)[0]!), current.length, l.length);
}
function overridden(): void {
  const all: L[] = [new L(new P('k', 8)), new E(new P('e', 2), new P('f', 3))];
  for (const it of all) console.log(it.sum(), it.length, it instanceof E, it.last()?.n);
  const e = new E();
  e.add(new P('1', 1));
  console.log(e.size, e.sum(), e.concat(all[1]!).length);
  e.length = 0;
  console.log(e.size, e[0]);
  const doubling = new Doubling();
  doubling.push(1, 2);
  doubling.push(5);
  console.log(doubling.length, doubling.join(), [...doubling], doubling.at(0));
  const seven = new Seven();
  seven.push(1, 2);
  console.log([...seven].join(), seven.length, seven[1]);
}
function lengths(): void {
  console.log(new Numbers(1, 2, 3).sum(), new Numbers(5).length, new Numbers().length);
  console.log(new Numbers(...[4]).length, new Numbers(...[4, 5]).sum());
  const n = new Numbers(1, 2, 3);
  console.log(n.map((it) => it * 2).join(), n.concat([4, 5]).length, n.filter((x) => x > 1).length);
  attempt(() => new Numbers(-1).length);
  attempt(() => new Numbers(1.5).length);
  const checked = new Checked([new P('z', 9)]);
  console.log(checked.length);
  // `filter` passes a length to the constructor.
  attempt(() => checked.filter(() => true).length);
}
export function main(): void {
  missing();
  overridden();
  lengths();
}
