// Classes that a program picks from a table and then makes with `new`.

let made = 0;

abstract class Shape {
  readonly id: number;
  constructor() {
    this.id = made++;
  }
  abstract area(): number;
  describe(): string {
    return `${this.id}:${this.constructor.name}:${this.area()}`;
  }
}
class Circle extends Shape {
  constructor(private readonly radius: number) {
    super();
  }
  area(): number {
    return 3 * this.radius * this.radius;
  }
}
class Square extends Shape {
  constructor(
    private readonly side: number,
    private readonly label = 'square',
  ) {
    super();
  }
  area(): number {
    return this.side ** 2;
  }
  override describe(): string {
    return `${this.label} ${super.describe()}`;
  }
}

type Maker = new (size: number) => Shape;

const table: Record<string, Maker> = { circle: Circle, square: Square };
const registry = new Map<string, Maker>();
registry.set('circle', Circle).set('square', Square);

function lookUp(name: string): Shape {
  const Found = registry.get(name);
  if (!Found) throw new Error(`no ${name}`);
  return new Found(4);
}

// Different numbers of arguments, evaluated once and in order.
class Point {
  constructor(
    public x: number,
    public y: number,
    ...others: number[]
  ) {
    this.count = others.length;
  }
  count: number;
  sum(): number {
    return this.x + this.y + this.count;
  }
}
class Point3 extends Point {
  z = 1;
  override sum(): number {
    return super.sum() + this.z;
  }
}

function note(log: string[], value: number): number {
  log.push(`argument ${value}`);
  return value;
}

function pick(log: string[], is3: boolean): new (...values: number[]) => Point {
  log.push('class');
  return is3 ? Point3 : Point;
}

// Unrelated classes, and one that throws.
class Cat {
  constructor(public name: string) {}
  speak(): string {
    return `${this.name} meows`;
  }
}
class Dog {
  constructor(public name: string) {
    if (name === '') throw new RangeError('no name');
  }
  speak(): string {
    return `${this.name} barks`;
  }
}

// Commands hold their class in an object.
class Handler {
  calls = 0;
  constructor(readonly name: string) {}
  run(input: string): string {
    this.calls++;
    return `${this.name}(${input})#${this.calls}`;
  }
}
class Loud extends Handler {
  override run(input: string): string {
    return super.run(input).toUpperCase();
  }
}
const commands: { name: string; type: typeof Handler }[] = [
  { name: 'say', type: Handler },
  { name: 'shout', type: Loud },
];

// Its static is assigned.
class Counted {
  static made = 0;
  constructor(public size = 1) {
    Counted.made += size;
  }
}
const counted: Record<string, typeof Counted> = { it: Counted };

// Another function gets into the table, so nothing is known of what it makes.
class Known {
  constructor(public value: number) {}
  twice(): number {
    return this.value * 2;
  }
}
const mixed: Record<string, new (value: number) => { twice(): number }> = { known: Known };
mixed.other = class {
  constructor(public value: number) {}
  twice(): number {
    return this.value * 20;
  }
};

// The function comes before what fills the `Map`, and nothing uses the table for these classes else.
abstract class Command {
  abstract cost(): number;
}
class Move extends Command {
  constructor(private steps: number) {
    super();
  }
  cost(): number {
    return this.steps * 2;
  }
}
class Turn extends Command {
  constructor(private angle: number) {
    super();
  }
  cost(): number {
    return this.angle / 90;
  }
}
const known = new Map<string, new (amount: number) => Command>();
function parse(text: string): Command {
  const [name, amount] = text.split(' ');
  const Found = known.get(name!);
  if (!Found) throw new Error(`no ${name}`);
  return new Found(Number(amount));
}
known.set('move', Move);
known.set('turn', Turn);

const never = new Map<string, new (amount: number) => Command>();
function makeNever(): number {
  const Found = never.get('move')!;
  return new Found(1).cost();
}

function attempt(action: () => unknown): void {
  try {
    console.log(action());
  } catch (error) {
    console.log(`${(error as Error).name}: ${(error as Error).message}`);
  }
}

export function main(): void {
  let total = 0;
  for (const name of ['circle', 'square', 'circle']) {
    const shape = new table[name]!(name.length);
    total += shape.area();
    console.log(shape.describe(), shape instanceof Circle, shape instanceof Shape);
  }
  console.log(total, lookUp('square').describe(), lookUp('circle').describe());
  attempt(() => lookUp('none'));
  attempt(() => new table.none!(1));
  console.log([Circle, Square].map((Made) => new Made(2).area()).join());

  const log: string[] = [];
  const points = [
    new (pick(log, false))(note(log, 1), note(log, 2), note(log, 3), note(log, 4)),
    new (pick(log, true))(note(log, 5), 7),
    new (pick(log, true))(...[1, 2, 3]),
  ];
  console.log(log.join(), points.map((it) => it.sum()).join());

  const animals = { cat: Cat, dog: Dog };
  for (const kind of ['cat', 'dog'] as const) {
    const Animal = animals[kind];
    console.log(new Animal(kind).speak());
  }
  attempt(() => new animals.dog('').speak());

  const handlers = commands.map((it) => new it.type(it.name));
  for (const handler of [...handlers, ...handlers]) console.log(handler.run('x'));
  console.log(new Known(1).twice(), new mixed.known!(2).twice(), new mixed.other!(3).twice());
  console.log(new counted.it!().size, new counted.it!(4).size, counted.it!.made);
  const any: unknown = lookUp('circle');
  console.log(Object.keys(any as object), (any as Shape).area());
  console.log(['move 3', 'turn 180'].map((it) => parse(it).cost()).join());
  attempt(() => parse('jump 1'));
  attempt(makeNever);
}
