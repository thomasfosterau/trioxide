// Static members of classes.
import { Money, Shape } from './all.js';
import { Counter as Other } from './counter.js';
import Registry from './registry.js';

class Point {
  static readonly ORIGIN = new Point(0, 0);
  static made = 0;
  static #last: Point | null = null;
  constructor(
    readonly x: number,
    readonly y: number,
  ) {}
  static of(x: number, y = x): Point {
    this.made++;
    return this.remember(new this(x, y));
  }
  static remember(point: Point): Point {
    Point.#last = point;
    return point;
  }
  static last(): string {
    return Point.#last?.show() ?? 'none';
  }
  static readonly parse = (text: string): Point => {
    const [x, y] = text.split(',').map(Number);
    return Point.of(x!, y);
  };
  distance(other: Point = Point.ORIGIN): number {
    return Math.hypot(this.x - other.x, this.y - other.y);
  }
  show(): string {
    return `(${this.x}, ${this.y})`;
  }
}

function points(): void {
  console.log(Point.last(), Point.made);
  const all = [Point.of(3, 4), Point.of(1), Point.parse('5,12')];
  console.log(all.map((it) => it.distance()).join(), Point.made, Point.last());
  console.log(['1,2', '3,4'].map(Point.parse).map((it) => it.show()).join(), Point.ORIGIN.show());
  Point.made = 10;
  Point.made += 5;
  [Point.made] = [Point.made * 2];
  console.log(Point.made--, Point.made);
}

// Fields are set in order, and are `undefined` before that.
class Order {
  static readonly before = Order.peek();
  static later: number | undefined = 5;
  static readonly after = Order.peek();
  static node: Order | null = new Order('node');
  static readonly names = [Order.node?.name, 'x'];
  readonly had = Order.node === undefined;
  constructor(readonly name: string) {}
  static peek(): string {
    return `${Order.later} ${Order.node?.name}`;
  }
}

function order(): void {
  console.log(Order.before, Order.after, Order.names.join(), Order.node?.had, new Order('b').had);
  Order.node = null;
  console.log(Order.peek());
}

// One instance for the whole program.
class Settings {
  private static instance?: Settings;
  readonly values = new Map<string, number>();
  private constructor() {}
  static get(): Settings {
    return (Settings.instance ??= new Settings());
  }
  set(name: string, value: number): this {
    this.values.set(name, value);
    return this;
  }
}

// Classes inherit the statics of others.
class Counter {
  static count = 100;
  static next(): number {
    return ++Counter.count;
  }
}
class Loud extends Counter {
  static label = 'loud';
  static describe(): string {
    return `${Loud.label} ${Loud.next()} ${this.label}`;
  }
}

// Something else sees these classes.
class Seen {
  static level = 1;
  static raise(): number {
    return ++this.level;
  }
}
class Child extends Seen {}
class Key {
  static #count = 0;
  static {
    Key.#count = 5;
  }
  static get count(): number {
    return Key.#count;
  }
}

function seen(): void {
  const classes = { Seen, Child };
  console.log(classes.Seen.raise(), Child.raise(), Child.raise(), Seen.level, Object.keys(Seen).join());
  console.log(Key.count);
}

// Static methods can be generators or async.
class Steps {
  static *upTo(end: number): Generator<number> {
    for (let i = 0; i < end; i++) yield i;
  }
  static async sum(end: number): Promise<number> {
    let sum = 0;
    for (const step of Steps.upTo(end)) sum += await Promise.resolve(step);
    return sum;
  }
}

// Functions that are used as values.
class Names {
  static readonly initial = (name: string): string => name.slice(0, 1);
  static shout(name: string, index: number): string {
    return name.toUpperCase() + index;
  }
}
function long(name: string): boolean {
  return name.length > 3;
}
const byLength = (a: string, b: string): number => a.length - b.length;
const add = (sum: number, name: string): number => sum + name.length;

function values(): void {
  const names = ['Beatrice', 'Al', 'Clementine'];
  console.log(names.map(Names.initial).join(), names.map(Names.shout).join());
  console.log(names.filter(long).join(), names.some(long), names.reduce(add, 0));
  console.log([...names].sort(byLength).join(), names.map(String).join());
  console.log(Names.initial.name, Names.shout.name, Names.shout.length);
}

export async function main(): Promise<void> {
  points();
  values();
  order();
  Settings.get().set('a', 1);
  console.log(Settings.get().set('b', 2).values.size, Settings.get() === Settings.get());
  console.log(Counter.next(), Loud.next(), Loud.describe(), Loud.count, Other.next(), Other.next());
  seen();
  console.log([...Steps.upTo(3)].join(), await Steps.sum(5));
  const total = Money.of(5).plus(Money.of(7, 'AUD')).plus(Money.ZERO);
  console.log(total.show(), Money.count, total instanceof Money);
  console.log(Shape.create('square', 3).area(), Shape.create('circle', 1).area(), Shape.kinds.join());
  Registry.add('one');
  Registry.add('two');
  console.log(Registry.list(), Registry.size, Registry.of(['a', 'b']).has('b'), new Registry().has('b'));
}
