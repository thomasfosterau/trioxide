// Parameters with default values.
class Point {
  constructor(
    readonly x = 0,
    readonly y = x,
    public label?: string,
  ) {}
  plus(other: Point, times = 1): Point {
    return new Point(this.x + other.x * times, this.y + other.y * times);
  }
  show(separator = ', ', { before = '(', after = ')' }: { before?: string; after?: string } = {}): string {
    return `${before}${this.x}${separator}${this.y}${after}${this.label ?? ''}`;
  }
}

function points(): void {
  const p = new Point(1).plus(new Point(2, 3)).plus(new Point(), 5);
  console.log(p.show(), p.show(' '), p.show(undefined, { before: '<' }), new Point(1, undefined, '!').show('/', { after: ']' }));
  let sum = new Point();
  for (let i = 0; i < 4; i++) sum = i % 2 ? sum.plus(p) : sum.plus(p, i);
  console.log(sum.show());
}

// Instances, `null` and functions as default values.
class Leaf {
  constructor(readonly name = 'leaf') {}
}
class Tree {
  constructor(
    readonly left: Leaf | null = new Leaf(),
    readonly right: Leaf | null = left,
    readonly visit: (name: string) => string = (name) => `${name}?`,
  ) {}
  names(): string {
    const { left, right } = this;
    return `${left ? this.visit(left.name) : 'none'} ${right === left} ${right?.name}`;
  }
}

function trees(): void {
  console.log(new Tree().names(), new Tree(null).names(), new Tree(new Leaf('a'), new Leaf('b')).names());
  console.log(new Tree(undefined, null, (it) => it.toUpperCase()).names());
}

// Constructors that do something before `super(…)` or throw.
abstract class Shape {
  readonly #id: string;
  constructor(id: string, readonly scale = 1) {
    if (!(scale > 0)) throw new RangeError(`scale of ${id}: ${scale}`);
    this.#id = id;
  }
  get id(): string {
    return this.#id;
  }
  abstract area(): number;
}
class Square extends Shape {
  side: number;
  constructor(side = 2, name = `square ${side}`, scale?: number) {
    const id = name.trim();
    super(id, scale);
    this.side = side;
  }
  area(): number {
    return this.side ** 2 * this.scale;
  }
}
class Unit extends Square {
  constructor({ name = 'unit' } = {}) {
    super(1, name);
  }
}

function shapes(): void {
  for (const shape of [new Square(), new Square(3, ' three '), new Unit(), new Unit({ name: 'one' }), new Square(3, 'x', 2)]) {
    console.log(shape.id, shape.area());
  }
  for (const scale of [0, NaN]) {
    try {
      new Square(1, 'bad', scale);
    } catch (error) {
      console.log(String(error));
    }
  }
}

// Default values are evaluated each time, in order, and only for `undefined`.
const log: string[] = [];
function note<T>(name: string, value: T): T {
  log.push(name);
  return value;
}
function ordered(a = note('a', 1), b: number | null = note('b', a + 1), c = note('c', () => a + (b ?? 0))): number {
  a += 10;
  return c() + a;
}
function failing(value: string = note('failing', [''])[1]!.length > 0 ? 'x' : 'y'): string {
  return value;
}
const arrow = (list: number[] = [], start = list.length): number => list.reduce((sum, it) => sum + it, start);
async function later(ms = 0, value = `after ${ms}`): Promise<string> {
  await new Promise((resolve) => setTimeout(resolve, ms));
  return value;
}
async function rejecting(value = failing()): Promise<string> {
  return value;
}
function* counted(from = 1, to = from + 2): Generator<number> {
  for (let i = from; i <= to; i++) yield i;
}
function counting(first: number, second = 2): number {
  return arguments.length + first + second;
}

async function functions(): Promise<void> {
  console.log(ordered(), ordered(5), ordered(5, null), ordered(undefined, 7, () => 100), log.join(' '));
  console.log(arrow(), arrow([1, 2]), arrow([1, 2], 0));
  try {
    failing();
  } catch (error) {
    console.log((error as Error).name, failing('given'));
  }
  console.log(await later(), await later(1), await later(undefined, 'given'));
  console.log(await rejecting('fine'), await rejecting().catch((error: Error) => error.name));
  console.log(...counted(), ...counted(3), ...counted(3, 3));
  console.log(counting(1), counting(1, 1), counting(1, undefined));
}

export async function main(): Promise<void> {
  points();
  trees();
  shapes();
  await functions();
}
