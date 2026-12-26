class Bag {
  total = 0; readonly names: string[];
  constructor(...names: string[]) { this.names = names; }
  add(...values: number[]): number { for (const it of values) this.total += it; return this.total; }
  log(level: string, ...rest: unknown[]): string { return `${level}:${rest.length}:${rest.join()}`; }
  static of(...names: string[]): Bag { return new Bag('of', ...names); }
  async later(...values: number[]): Promise<number> { await null; return this.add(...values); }
  *each(...values: number[]): Generator<number> { yield* values; yield this.total; }
  me(...others: Bag[]): boolean { return others[0] === this; }
}
class Sub extends Bag {
  constructor(first: string, ...args: string[]) { super(first, ...args, 'end'); }
  override add(...values: number[]): number { return super.add(...values) + values.length; }
  override log(): string { return 'sub'; }
}
class Quiet extends Bag { constructor(...args: string[]) { super(...args); args.push('later'); } }
class Plain { [key: string]: unknown; items: unknown[]; constructor(first: number, ...rest: unknown[]) { this.items = [first, rest.length, ...rest]; } count(a: number, ...rest: unknown[]): string { return `${a}/${rest.length}/${rest.join()}`; } }
class Frozen { readonly all: unknown[]; constructor(first: number, ...others: unknown[]) { this.all = [first, others.length, ...others]; } list(a: number, ...others: unknown[]): string { return `${a}/${others.length}/${others.join()}`; } }
function trace<T>(name: string, value: T): T { console.log('eval', name); return value; }
function* gen(): Generator<number> { console.log('start'); yield 1; yield 2; console.log('end'); }
function look(it: any): void { console.log(it.add(1, 2, 3), it.add(), it.add.length, it.log('a', 4, 5), it.log(), it.names, it.add(...[7, 8])); }
export async function main(): Promise<void> {
  const bag = new Bag('x', 'y'); const n = [1, 2]; const rest = 'rest';
  console.log(bag.add(...n), bag.add(...n, 4), bag.add(4, ...n, ...[9]), bag.log('l', ...n, rest), Bag.of('a', 'b').names);
  console.log(bag.add(trace('a', 1), ...gen(), trace('b', 3)));
  const all: Bag[] = [bag, new Sub('s', ...['t', 'u'])]; for (const it of all) console.log(it.add(...n, 4), it.log('z', ...gen()), it.names);
  const shared = ['q']; const quiet = new Quiet(...shared); console.log(shared, quiet.names);
  look(bag); look(new Sub('s'));
  console.log(await bag.later(1, 2), [...bag.each(...n, 5)], bag.me(bag), bag.me(...all), all[1]!.me(...all));
  const plain = new Plain(1, 2, 3); plain['x'] = 1; console.log(plain.items, plain.count(1, 2, 3), plain.count(1), new Plain(1).items, new Plain(1, ...n).items);
  const frozen = Object.freeze(new Frozen(1, 2, 3)); console.log(frozen.all, frozen.list(1, 2, 3), frozen.list(1), Object.freeze(new Frozen(1)).all);
  const table: Record<string, any> = { bag, frozen, n: 5 };
  for (const key of Object.keys(table)) if (key !== 'n') console.log(key, table[key].add?.(1, 2, 3), table[key].list?.(9, 8, 7), table[key].log?.('m', 6, ...n));
  try { bag.add(...(null as unknown as number[])); } catch (it) { console.log((it as Error).message); }
  try { bag.add(...(5 as unknown as number[])); } catch (it) { console.log((it as Error).message); }
  const maybe: Bag | undefined = n.length > 5 ? bag : undefined; console.log(maybe?.add(...gen()));
}
