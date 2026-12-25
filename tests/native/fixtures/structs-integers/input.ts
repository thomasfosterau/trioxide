import { Random, calledSoFar, clampIndex } from './random.js';

class Scanner {
  private position = 0;
  line = 1;
  readonly text: string;

  constructor(text: string) {
    this.text = text;
  }

  get isDone(): boolean {
    return this.position >= this.text.length;
  }

  get rest(): number {
    return this.text.length - this.position;
  }

  next(): number {
    const code = this.text.charCodeAt(this.position++);
    if (code === 10) this.line += 1;
    return code;
  }

  skip(count: number): number {
    return (this.position += count);
  }

  back(): number {
    return --this.position;
  }
}

function scan(text: string): string {
  const scanner = new Scanner(text);
  let digits = 0;
  let letters = 0;
  while (!scanner.isDone) {
    const code = scanner.next();
    if (code >= 48 && code <= 57) digits++;
    else if (code >= 97 && code <= 122) letters++;
  }
  // Past the end, a code is `NaN` and the position still counts.
  const past = scanner.next();
  return `${digits} ${letters} ${scanner.line} ${past} ${scanner.rest} ${scanner.skip(5)} ${scanner.back()}`;
}

function fibonacci(n: number): number {
  return n < 2 ? n : fibonacci(n - 1) + fibonacci(n - 2);
}

function power(base: number, exponent: number): number {
  let result = 1;
  for (let i = 0; i < exponent; i++) result *= base;
  return result;
}

function sumTo(n: number, total: number): number {
  if (n === 0) return total;
  return sumTo(n - 1, total + n);
}

/** Grows past 2^53, where a Number no longer changes when one is added. */
class Counter {
  count: number;
  steps = 0;

  constructor(from: string) {
    this.count = from.length;
  }

  double(): number {
    this.steps++;
    this.count = this.count * 2 + 1;
    return this.count;
  }

  increment(): number {
    return this.count++;
  }
}

class Tally {
  value = 0;

  add(amount: number): void {
    this.value += amount;
  }

  /** `0 * -1` is `-0`, which no integer is. */
  negate(): void {
    this.value *= -1;
  }
}

class Mixed {
  size = 0;
  grow(by: number): number {
    this.size += by;
    return this.size;
  }
}

interface Shape {
  sides(extra: number): number;
}

class Square implements Shape {
  sides(extra: number): number {
    return 4 + extra;
  }
}

class Polygon implements Shape {
  count: number;
  constructor(names: string[]) {
    this.count = names.length;
  }
  sides(extra: number): number {
    return this.count * extra;
  }
}

class Circle implements Shape {
  sides(extra: number): number {
    return extra / 0;
  }
}

let nextId = 1;

function createId(): number {
  return nextId++;
}

interface Entry {
  id: number;
  length: number;
  ratio: number;
}

function entry(name: string): Entry {
  return { id: createId(), length: name.length, ratio: name.length / 4 };
}

function closures(items: string[]): string {
  let seen = 0;
  let last = -1;
  const visit = (index: number): void => {
    seen += index + 1;
    last = index;
  };
  items.forEach((_, index) => visit(index));
  const later = (): number => seen * 10 + last;
  return `${seen} ${last} ${later()}`;
}

function optional(items: string[], start = items.length): number {
  return start - 1;
}

function hash(text: string): number {
  let value = 5381;
  for (let i = 0; i < text.length; i++) value = Math.imul(value, 33) ^ text.charCodeAt(i);
  return value >>> 0;
}

const TABLE_SIZE = 64;

class Table {
  private readonly slots: number[] = [];
  used = 0;

  constructor() {
    for (let i = 0; i < TABLE_SIZE; i++) this.slots.push(-1);
  }

  insert(text: string): number {
    let slot = hash(text) % TABLE_SIZE;
    while (this.slots[slot] !== -1) slot = (slot + 1) % TABLE_SIZE;
    this.slots[slot] = text.length;
    this.used++;
    return slot;
  }
}

export function main(): void {
  console.log(scan('ab12\ncd3\n\nz'));
  console.log(fibonacci(20), power(3, 20), power(3, 60), sumTo(100, 0));

  const random = new Random(12345);
  const picked: number[] = [];
  for (let i = 0; i < 8; i++) picked.push(random.next(100));
  console.log(picked.join(','), calledSoFar());
  for (let i = 0; i < 5; i++) console.log(random.coarse());
  console.log(clampIndex(-3, 5), clampIndex(9, 5), clampIndex(2, 5), clampIndex(picked.length, 3));

  const counter = new Counter('abc');
  for (let i = 0; i < 70; i++) counter.double();
  console.log(counter.count, counter.steps, counter.increment(), counter.increment(), counter.count);

  const tally = new Tally();
  tally.negate();
  console.log(Object.is(tally.value, -0), 1 / tally.value);
  tally.add(3);
  tally.negate();
  console.log(tally.value);

  const mixed = new Mixed();
  console.log(mixed.grow(1), mixed.grow(0.5), mixed.grow(picked.length));

  const shapes: Shape[] = [new Square(), new Polygon(['a', 'b', 'c']), new Circle()];
  console.log(shapes.map((shape) => shape.sides(picked.length)).join(' '));

  const entries = ['one', 'three', 'fifteen'].map(entry);
  console.log(JSON.stringify(entries), createId());
  const [first] = entries;
  if (first) {
    const { id, length } = first;
    console.log(id + length, { ...first, length: length * 2 });
  }

  console.log(closures(['a', 'b', 'c', 'd']));
  console.log(optional(['x', 'y']), optional(['x'], 10));

  const table = new Table();
  console.log(['a', 'b', 'aa', 'q', 'a'].map((text) => table.insert(text)).join(' '), table.used);
}
