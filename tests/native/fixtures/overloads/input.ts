// Methods with overloads or without a body, which only are types, called in ways that the compiler
// can't tell apart.

class Doubler {
  apply(value: number): number;
  apply(value: string): string;
  apply(value: any): any {
    return value + value;
  }
}

abstract class Shape {
  abstract area(): number;
  describe(): string {
    return `area ${this.area()}`;
  }
}

class Square extends Shape {
  constructor(private side: number) {
    super();
  }
  area(): number {
    return this.side ** 2;
  }
}

interface Applies {
  apply(value: any): any;
}

export function main(): void {
  const all: Applies[] = [new Doubler(), { apply: (value) => value + 1 }];
  for (const one of all) console.log(one.apply(1), one.apply("a"));
  const shapes: { describe(): string }[] = [new Square(3), { describe: () => "none" }];
  for (const shape of shapes) console.log(shape.describe());
}
