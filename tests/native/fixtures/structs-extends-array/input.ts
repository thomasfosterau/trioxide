// Classes that extend `Array` hold a typed list.
class Stack<T> extends Array<T> {
  peek(): T | undefined { return this[this.length - 1]; }
  get isEmpty(): boolean { return this.length === 0; }
  pushAll(...items: T[]): this { for (const it of items) this.push(it); return this; }
  drain(): T[] { const out: T[] = []; while (this.length > 0) out.push(this.pop()!); return out; }
}
class Item { constructor(readonly name: string, readonly price: number) {} }
class Cart extends Array<Item> {
  owner: string;
  constructor(owner: string) { super(); this.owner = owner; }
  total(): number { return this.reduce((sum, it) => sum + it.price, 0); }
  names(): string[] { return this.map((it) => it.name); }
  cheap(limit: number): Item[] { return this.filter((it) => it.price < limit); }
  replace(index: number, item: Item): void { this[index] = item; }
}
class Vector extends Array<number> {
  constructor(...items: number[]) { super(...items); }
  dot(other: Vector): number { let sum = 0; for (let i = 0; i < this.length; i++) sum += this[i]! * other[i]!; return sum; }
  norm(): number { let s = 0; for (const x of this) s += x * x; return Math.sqrt(s); }
}
class Pair extends Vector { constructor(a: number, b: number) { super(a, b); } swap(): this { this.reverse(); return this; } }
export function main(): void {
  const s = new Stack<Item>();
  s.push(new Item('a', 1), new Item('b', 2));
  s.pushAll(new Item('c', 3), new Item('d', 4));
  console.log(s.peek()?.name, s.length, s.isEmpty, s.indexOf(s[1]!), s.includes(s[0]!));
  for (const it of s) console.log(it.name, it.price);
  console.log([...s].length, s.at(-1)!.name, s.find((it) => it.price > 2)?.name);
  s.forEach((it, i) => console.log(i, it.name));
  console.log(s.slice(1, 3).length, s.concat(s).length, s.splice(1, 1)[0]!.name, s.length);
  console.log(s.drain().map((it) => it.name).join(), s.isEmpty, s.peek());
  const c = new Cart('Ann');
  c.push(new Item('x', 5)); c.push(new Item('y', 15));
  c.replace(0, new Item('z', 7));
  console.log(c.owner, c.total(), c.names().join('+'), c.cheap(10).length);
  c.sort((a, b) => b.price - a.price);
  console.log(c.names().join('+'), c.some((it) => it.price > 14), c.every((it) => it.price > 14));
  c.length = 0;
  console.log(c.length, c.total());
  const v = new Vector(1, 2, 3), w = new Vector(4, 5, 6);
  console.log(v.dot(w), v.norm(), v.join('-'), Math.max(...v));
  const three = new Vector(3);
  console.log(three.length, three[0], three.fill(2).norm());
  const p = new Pair(3, 4);
  console.log(p.norm(), p.swap()[0], p.swap().join(), p instanceof Array, Array.isArray(p), p instanceof Vector, p instanceof Pair, v instanceof Pair);
  const maybe: Stack<Item> | undefined = s.length > 5 ? s : undefined;
  console.log(maybe?.length, maybe?.[0]);
}
