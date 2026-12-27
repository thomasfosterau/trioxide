// Functions that take an Iterable, given lists, sets, maps, generators, texts and objects.
import { sum, toSet, zip as zipped } from './lists.js';

interface Item {
  id: number;
  tags: string[];
}

function* enumerate<T>(values: Iterable<T>, from = 0): Generator<[number, T]> {
  let index = from;
  for (const value of values) yield [index++, value];
}

/** Passes on what it gets. */
function mean(values: Iterable<number>): number {
  const list = [...values];
  return list.length === 0 ? 0 : sum(values) / list.length;
}

function count(numbers: number[]): number {
  numbers.push(1);
  return sum(numbers);
}

class Index {
  private readonly items = new Map<number, Item>();
  addAll(items: Iterable<Item>, tags?: Iterable<string>): this {
    for (const item of items) {
      this.items.set(item.id, item);
      if (tags) item.tags.push(...tags);
    }
    return this;
  }
  text(): string {
    return [...this.items.values()].map((it) => `${it.id}:${it.tags.join('+')}`).join(' ');
  }
}

class Countdown implements Iterable<number> {
  constructor(private readonly from: number) {}
  *[Symbol.iterator](): Generator<number> {
    for (let i = this.from; i > 0; i--) yield i;
  }
}

/** The list changes in the loop. */
function doubled(values: Iterable<number>, out: number[]): string {
  for (const value of values) if (value < 10) out.push(value * 2);
  return out.join();
}

function isList(values: Iterable<unknown>): boolean {
  return Array.isArray(values);
}

function untyped(values: any): number {
  return sum(values);
}

function* some(): Generator<number> {
  yield 3;
  yield 4;
}

export function main(): void {
  const numbers = [1, 2, 3];
  const set = new Set([4, 5]);
  console.log(sum(numbers), sum(set), sum([]), sum(some()), sum(new Countdown(4)), sum([7, 8].values()));
  console.log(sum(new Map([[1, 2]]).keys()), untyped([1, 1]), untyped(new Set([9])));
  console.log(mean(numbers), mean(set), mean(new Countdown(3)), count(numbers), numbers.length);

  for (const [index, name] of enumerate(['a', 'b'], 1)) console.log(index, name);
  for (const [index, letter] of enumerate('hé😀')) console.log(index, letter);
  for (const [index, [key, value]] of enumerate(new Map([['k', 1]]))) console.log(index, key, value);

  const pairs: string[] = [];
  for (const [x, y] of zipped(numbers, ['x', 'y', 'z'])) pairs.push(`${x}${y}`);
  for (const [x, y] of zipped(set, some())) pairs.push(`${x}${y}`);
  console.log(pairs.join(), [...toSet(numbers)].join(), toSet(['a', 'a']).size, toSet('noon').size);

  const items: Item[] = [
    { id: 1, tags: [] },
    { id: 2, tags: ['x'] },
  ];
  console.log(new Index().addAll(items).addAll(new Set(items), ['t']).addAll([], undefined).text());
  console.log(items[0].tags.length);

  const growing = [1, 5];
  console.log(doubled(growing, growing));
  console.log(isList(numbers), isList(set));
}
