// Classes that extend each other, whose instances are Rust structs where nothing can tell.
import { heaviest, Leaf, Node, Pair, Shape } from './shapes.js';

abstract class Figure {
  scale = 2;
  abstract area(): number;
  grow(by: number): void {
    this.scale += by;
  }
  label(prefix: string): string {
    return `${prefix}${this.area() * this.scale}`;
  }
}

class Square extends Figure {
  constructor(public side: number) {
    super();
  }
  area(): number {
    return this.side * this.side;
  }
}

class Circle extends Figure {
  radius = 3;
  area(): number {
    return Math.round(3 * this.radius * this.radius);
  }
  label(prefix: string): string {
    return `${super.label(prefix)} round`;
  }
}

/** Has neither a constructor nor fields. */
class Cell extends Square {
  area(): number {
    return super.area() + 1;
  }
}

function figures(count: number): void {
  const all: Figure[] = [];
  for (let index = 0; index < count; index++) {
    if (index % 3 === 0) all.push(new Square(index));
    else if (index % 3 === 1) all.push(new Circle());
    else all.push(new Cell(index));
  }
  let total = 0;
  for (const figure of all) {
    figure.grow(1);
    total += figure.area();
    console.log(figure.label('area '), figure.scale);
  }
  console.log(total);
  for (const figure of all) {
    console.log(
      figure instanceof Figure,
      figure instanceof Square,
      figure instanceof Cell,
      figure instanceof Circle,
      figure instanceof Leaf,
    );
  }
  const none = all.pop();
  const missing = all.length > 100 ? all.pop() : null;
  console.log(none instanceof Cell, missing instanceof Cell, missing instanceof Figure);
}

const order: string[] = [];
function note(what: string): number {
  order.push(what);
  return order.length;
}

/** The order in which fields and constructors run. */
class Base {
  first = note('field of Base');
  constructor(value: number) {
    note(`constructor of Base ${value}`);
    this.start();
  }
  start(): void {
    note('start of Base');
  }
}
class Middle extends Base {
  second = note('field of Middle');
}
class Last extends Middle {
  third = note(`field of Last after ${this.second}`);
  constructor(value: number) {
    super(note('argument') + value);
    note(`constructor of Last ${this.first} ${this.second} ${this.third}`);
  }
  start(): void {
    super.start();
    // Its own fields have no values yet.
    note(`start of Last ${this.third} ${this.second}`);
  }
}

/** Members that only some classes have. */
class Animal {
  #secret = 7;
  constructor(public name: string) {}
  secret(): number {
    return this.#secret;
  }
  same(other: Animal): boolean {
    return this === other || this.#secret !== other.#secret;
  }
}
class Dog extends Animal {
  tricks = 1;
  bark(times: number): string {
    this.tricks += times;
    return `${this.name} barks ${this.tricks}`;
  }
}
class Cat extends Animal {
  lives = 9;
  #hidden = 8;
  hidden(): number {
    return this.#hidden + this.secret();
  }
}
function visit(animal: Animal): void {
  if (animal instanceof Dog) console.log(animal.bark(2), animal.tricks);
  else console.log(animal.name, (animal as Cat).lives);
  try {
    console.log((animal as Dog).bark(note('bark')));
  } catch (error) {
    console.log(String(error));
  }
}

/** Methods that return and take other types. */
class Source {
  read(at: number, from?: Source): unknown {
    return from ? at : 'none';
  }
  self(): Source {
    return this;
  }
}
class Counted extends Source {
  count = 0;
  read(at: number): number {
    this.count += at;
    return this.count;
  }
  self(): Counted | null {
    return this.count > 3 ? this : null;
  }
}

/** Closures hold instances of a class that extends another. */
class Timer {
  ticks = 0;
  listeners: (() => void)[] = [];
  tick(): void {
    this.ticks++;
    for (const listener of this.listeners) listener();
  }
}
class Alarm extends Timer {
  rung = 0;
  constructor(readonly at: number) {
    super();
    this.listeners.push(() => {
      if (this.ticks === this.at) this.rung++;
    });
  }
}

/** Objects, because something can tell. */
class Kept {
  #same = 1;
  kept(): number {
    return this.#same;
  }
}
class KeptToo extends Kept {
  #same = 2;
  sum(): number {
    return this.kept() + this.#same;
  }
}
class Seen {
  value = 1;
}
class SeenToo extends Seen {
  other = 2;
}
class Failure extends Error {
  constructor(readonly code: number) {
    super(`code ${code}`);
  }
}
class Named extends Shape {
  constructor() {
    super('named');
    console.log(new.target === Named);
  }
}

export function main(): void {
  figures(6);

  new Last(10);
  new Middle(20);
  console.log(order.join('\n'));

  const dog = new Dog('Rex');
  const cat = new Cat('Tom');
  visit(dog);
  visit(cat);
  console.log(cat.hidden(), dog.same(cat), dog.same(dog), order.length);

  let source: Source = new Source();
  for (let index = 1; index < 5; index++) {
    console.log(source.read(index, source), source.self() === source);
    source = index % 2 ? new Counted() : source;
  }

  const alarm = new Alarm(2);
  alarm.tick();
  alarm.tick();
  alarm.tick();
  console.log(alarm.rung, alarm.ticks);

  const leaves: Node[] = [];
  for (let index = 0; index < 3; index++) leaves.push(new Leaf(index));
  const pair = new Pair(10, leaves[0]!, new Pair(11, leaves[1]!, leaves[2]!));
  pair.next = pair;
  leaves[0]!.next = pair;
  leaves.push(pair);
  console.log(heaviest(leaves)?.describe(), pair.next === pair);

  console.log(new KeptToo().sum());
  console.log(new SeenToo(), Object.keys(new SeenToo()));
  try {
    throw new Failure(3);
  } catch (error) {
    console.log(error instanceof Failure && error.code, String(error));
  }
  console.log(new Named().name);
}
