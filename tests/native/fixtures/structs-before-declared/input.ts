// Functions that are written above the classes they use. Using a class before it is declared
// throws, whichever way.
function attempt(run: () => unknown): unknown {
  try {
    return run();
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
}

const make = (side: number): Square => new Square(side);
const isSquare = (it: unknown): boolean => it instanceof Square;
const isProblem = (it: unknown): boolean => it instanceof Problem;

function all(): void {
  console.log(attempt(() => make(2).scale(3).area()));
  console.log(attempt(() => Shape.unit().area()));
  console.log(attempt(() => isSquare(1)));
  console.log(attempt(() => isProblem(new Error('other'))));
  console.log(attempt(() => ok(4).map((it) => it + 0.5).value));
}

abstract class Shape {
  static unit(): Shape {
    return new Square(1);
  }

  abstract area(): number;

  scale(by: number): Shape {
    return new Square(Math.sqrt(this.area()) * by);
  }
}

function ok<T>(value: T): Ok<T> {
  return new Ok(value);
}

function local(value: number): void {
  const read = () => new Local(value).twice();
  console.log(attempt(read));
  class Local {
    value: number;

    constructor(value: number) {
      this.value = value;
    }

    twice(): number {
      return this.value * 2;
    }
  }
  console.log(attempt(read));
}

function parent(): unknown {
  class Child extends Late {
    y = 2;
  }
  const child = new Child();
  return child.x + child.y;
}

export function main(): void {
  local(1);
  local(2);
  all();
  console.log(isSquare(make(2)), isSquare({}), isProblem(new Problem(3)));
  console.log([ok(1), ok('two')].map((it) => (it instanceof Ok ? it.value : it)));
  console.log(attempt(parent));
}

all();
console.log(attempt(parent));

class Square extends Shape {
  side: number;

  constructor(side: number) {
    super();
    this.side = side;
  }

  area(): number {
    return this.side ** 2;
  }
}

class Problem extends Error {
  constructor(code: number) {
    super(`code ${code}`);
  }
}

class Ok<T> {
  value: T;

  constructor(value: T) {
    this.value = value;
  }

  map<U>(change: (it: T) => U): Ok<U> {
    return ok(change(this.value));
  }
}

class Late {
  x = 1;
}
