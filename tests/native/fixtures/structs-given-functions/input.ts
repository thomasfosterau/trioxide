// Methods of arrays of instances that call functions which other functions made, or that fields hold.
class Item {
  constructor(readonly name: string, public size: number, readonly tags: string[] = []) {}
  isBig(): boolean { return this.size > 3; }
}
type Order = (a: Item, b: Item) => number;
class Plain { constructor(readonly name: string, readonly tags: string[]) {} }
type Test = (item: Plain, index: number, all: Plain[]) => unknown;
class Queue {
  private items: Item[] = [];
  calls = 0;
  constructor(private order: Order, private readonly changed?: (item: Item) => void) {}
  push(...added: Item[]) { for (const it of added) { this.items.push(it); this.items.sort(this.order); if (this.changed) added.forEach(this.changed); } return this; }
  turn() { this.order = reversed(this.order); this.items.sort(this.order); }
  toString() { return names(this.items); }
}
type State = { count: number; last?: Item };
const by = (key: "name" | "size"): Order => (a, b) => (a[key] < b[key] ? -1 : a[key] > b[key] ? 1 : 0);
const reversed = (order: Order): Order => (a, b) => order(b, a);
const larger = (than: number) => (item: Item) => item.size > than;
const names = (list: readonly Item[]) => list.map((it) => it.name).join();

export function main(): void {
  const items: Item[] = [];
  for (const [i, name] of ["pear", "fig", "apple", "kiwi", "date"].entries()) items.push(new Item(name, (i * 7) % 5, i % 2 ? ["odd"] : []));
  console.log(names(items.sort(by("name"))), names([...items].sort(reversed(by("size")))), names(items.toSorted(by("size"))));
  console.log(names(items.filter(larger(1))), items.find(larger(3))?.name, items.findIndex(larger(9)), items.some(larger(3)), items.every(larger(0)), items.findLast(larger(1))?.name, items.findLastIndex(larger(1)));
  const tests: Record<string, Test> = { tag: (it) => it.tags[0], tags: (it) => it.tags, index: (_, i) => i, last: (it, i, all) => all.length - 1 === i && it, nothing: () => undefined };
  const plain = items.map((it) => new Plain(it.name, it.tags));
  for (const [name, test] of Object.entries(tests)) console.log(name, plain.filter(test).length, plain.some(test), plain.every(test));
  let seen = 0;
  const queue = new Queue(by("size"), (it) => { seen += it.size; }).push(...items);
  console.log(String(queue), seen); queue.turn(); console.log(String(queue));
  const reducer = (step: number) => (state: State, item: Item, index: number): State => ({ count: state.count + step * index, last: item });
  const state = items.reduce(reducer(2), { count: 1 }); console.log(state.count, state.last?.name);
  const larger2 = (sign: number) => (a: Item, b: Item) => (sign * (a.size - b.size) >= 0 ? a : b);
  console.log(items.reduce(larger2(1)).name, items.reduceRight(larger2(-1)).name);
  try { ([] as Item[]).reduce(larger2(1)); } catch (error) { console.log(String(error)); }
  const renamed = (suffix: string) => (it: Item) => new Item(it.name + suffix, it.size);
  console.log(names(items.map(renamed("s"))), items.map(((n: number) => (it: Item, i: number) => it.size * n + i)(3)).join());
  const shrinking = (list: Item[]) => (it: Item) => { if (it.size === 3) list.length = 2; return true; };
  const copy = [...items]; console.log(copy.filter(shrinking(copy)).length, copy.length);
  const growing = (list: Item[]) => (it: Item) => { if (list.length < 9) list.push(it); };
  copy.forEach(growing(copy)); console.log(copy.length);
  const failing = (at: number) => (it: Item, i: number) => { if (i === at) throw new RangeError(`at ${it.name}`); return it; };
  try { items.map(failing(2)); } catch (error) { console.log(String(error)); }
  const later = (ms: number) => async (it: Item) => { await null; return it.size + ms; };
  void Promise.all(items.map(later(1))).then((sizes) => console.log(sizes.join()));
  const kept = [items[0]!, , items[1]!]; let holes = 0;
  const count = (n: number) => (it: Item | undefined) => { holes += n; return it === undefined; };
  console.log(kept.findIndex(count(1)), holes, kept.filter(count(10)).length, holes);
  const pick = items.length > 3 ? by("name") : by("size"); console.log(names(items.toSorted(pick)));
  const words = ["b", "a", "c"]; const cmp = (sign: number) => (a: string, b: string) => sign * (a < b ? -1 : 1); console.log(words.sort(cmp(-1)).join(), [3, 1, 2].sort(((s: number) => (a: number, b: number) => s * (a - b))(1)).join());
}
