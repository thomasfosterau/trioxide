// Constructors that are called directly do what `new` does: arguments first, then fields, then
// the constructor, whose result isn't used.
const log: unknown[] = [];
const note = <T>(value: T): T => {
  log.push(value);
  return value;
};
const attempt = (run: () => unknown): unknown => {
  try {
    return run();
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
};

class Point {
  constructor(public x: number, public y: number) {}
  plus(other: Point): Point {
    return new Point(this.x + other.x, this.y + other.y);
  }
}
class Ordered {
  first = note('field');
  second;
  constructor(a: unknown, b?: unknown) {
    note('constructor');
    this.second = [this.first, a, b];
  }
}
class Early {
  done = false;
  constructor(stop: boolean) {
    if (stop) return;
    this.done = true;
  }
}
class Shared {
  read: () => number;
  constructor(public value: number) {
    let calls = 0;
    this.read = () => (calls += 1) + this.value;
  }
}
class Hidden {
  #secret: number;
  static made = 0;
  constructor(secret: number) {
    this.#secret = secret;
    Hidden.made++;
  }
  reveal(): number { return this.#secret; }
}
class Fails {
  constructor(message: string) {
    throw new RangeError(message);
  }
}
class Forever {
  inner: Forever;
  constructor() {
    this.inner = new Forever();
  }
}
class Reassigned {
  constructor(value: number) {
    value *= 2;
    log.push(value);
  }
}
class Base {
  kind;
  constructor(kind: string) { this.kind = kind; }
}
class Derived extends Base {
  constructor() { super('derived'); }
}
let Changing: new (value: number) => unknown = Point as never;

export function main(): void {
  let total = new Point(0, 0);
  for (let i = 0; i < 5; i++) total = total.plus(new Point(i, -i));
  console.log(total, total instanceof Point, total.constructor === Point);

  console.log(new Ordered(note('a'), note('b')).second, log.splice(0).join());
  console.log(new Ordered(1), new Early(true), new Early(false), log.splice(0).length);

  const shared = new Shared(10), other = new Shared(20);
  console.log(shared.read(), shared.read(), other.read());
  console.log(new Hidden(4).reveal(), new Hidden(5).reveal(), Hidden.made);
  console.log(attempt(() => new Fails('no')), attempt(() => new Forever()));
  new Reassigned(4);
  console.log(log.splice(0));

  // The same constructors through their objects.
  console.log(Reflect.construct(Point, [7, 8]), new Base('base'), new Derived());
  console.log(attempt(() => (Point as any)(1, 2)), Point.length, Ordered.length, Point.name);
  console.log(new (class extends Point {})(3, 4));
  const kinds = [Early, Base].map((kind) => new (kind as any)(kind === Early ? true : 'x'));
  console.log(kinds);
  console.log(new Changing(1));
  Changing = Reassigned;
  console.log(new Changing(1), log.splice(0));
  console.log(attempt(() => new Late(1)));
  class Late { constructor(public at: number) {} }
  console.log(new Late(2));
  console.log(new (Early as any)(...[true]), new Early(note(false), ...([note(1)] as [])), log.length);
}
