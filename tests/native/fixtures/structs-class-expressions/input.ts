// Classes that variables hold, as bundlers write them.
import { corners, Shape, Square, unit } from './shapes.js';

const readers = [() => typeof Late, () => String(Late2), () => typeof Self.before];
const early: string[] = readers.map(tryRead);

function tryRead(read: () => string): string {
  try {
    return read();
  } catch (error) {
    return String(error);
  }
}

// Read before it runs, when a `var` is `undefined`.
var Late = class {
  value = 1;
};
var Late2 = class Late2 {
  value = 2;
};

const tooEarly = () => String(new Constant(1).x);
early.push(tryRead(tooEarly));
const Constant = class {
  constructor(readonly x: number) {}
};
early.push(tryRead(tooEarly));

const Point = class {
    constructor(
      readonly x: number,
      readonly y: number,
    ) {}
    plus(other: Point): Point {
      return new Point(this.x + other.x, this.y + other.y);
    }
  },
  origin = new Point(0, 0);
type Point = InstanceType<typeof Point>;

let Stack = class<T> {
  readonly #items: T[] = [];
  push(item: T): this {
    this.#items.push(item);
    return this;
  }
  pop(): T | undefined {
    return this.#items.pop();
  }
  get size(): number {
    return this.#items.length;
  }
};

// A class with another name.
const Outer = class Inner {
  clone(): Inner {
    return new Inner();
  }
};

// One that is assigned again.
let Changing: new () => { kind(): string } = class {
  kind() {
    return 'first';
  }
};

// One that has no value yet while its static members are evaluated.
var Self = class {
  static before: unknown = Self;
  static later = () => Self;
};

export function main() {
  console.log(early.join('; '));
  console.log(new Late().value + new Late2().value, new Constant(4).x);
  let sum = origin;
  for (let i = 0; i < 5; i++) {
    sum = sum.plus(new Point(i, i * 2));
  }
  console.log(sum.x, sum.y);
  const shapes = [new Shape('none'), new Square(3), Square.of(4), unit()];
  console.log(shapes.map((it) => it.show()).join(), Square.made, corners);
  console.log(shapes.filter((it) => it instanceof Square).length);
  const stack = new Stack<number>().push(1).push(2);
  console.log(stack.pop(), stack.size);
  console.log(Outer.name, new Outer().clone() instanceof Outer);
  console.log(new Changing().kind());
  Changing = class {
    kind() {
      return 'second';
    }
  };
  console.log(new Changing().kind(), Changing.name);
  console.log(Self.before, Self.later() === Self, Self.name);
}
