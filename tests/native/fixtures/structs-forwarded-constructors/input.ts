// For targets before ES2022, TypeScript gives a class with fields that extends another one a
// constructor that passes all its arguments on.
class Shape {
  constructor(
    public name: string,
    private scale = 2,
  ) {}
  area(): number {
    return 0;
  }
  big(): number {
    return this.area() * this.scale;
  }
}
class Square extends Shape {
  side = 3;
  override area(): number {
    return this.side * this.side;
  }
}
class Tall extends Square {
  height = 4;
  override area(): number {
    return this.side * this.height;
  }
}
class Failed extends Error {
  code = 7;
}
class Listed extends Shape {
  readonly given: unknown[];
  constructor(...args: [string, number?]) {
    super(...args);
    this.given = args;
  }
}

let order = "";
function next(name: string): string {
  order += name;
  return name;
}

// Functions that nothing calls don't matter to what the classes become.
class Unused {
  constructor(readonly shape: Shape) {}
  static of(value: unknown): Unused {
    return new Unused(value as Shape);
  }
}
export function never(it: any): unknown {
  return Unused.of(it).shape.big() + it.shape.big();
}

export function main(): void {
  let sum = 0;
  for (let i = 0; i < 100; i++) {
    const it: Shape = i % 2 ? new Square("s") : new Tall("t", 3);
    sum += it.big() + it.name.length;
  }
  console.log(sum, Shape.length, Square.length, Tall.length, Listed.length);
  console.log(new Tall(next("a"), next("b").length).big(), order);
  // @ts-expect-error: more arguments than parameters are evaluated too.
  console.log(new Square(next("c"), 5, next("d")).big(), order);
  console.log(new Square("e", undefined).big(), JSON.stringify(new Tall("f", 1)));
  const listed = new Listed("g", 4);
  console.log(listed.given.length, listed.name, listed.big());
  try {
    throw new Failed("x", { cause: 1 });
  } catch (error) {
    if (error instanceof Failed) console.log(error.message, error.code, error.cause);
  }
}
