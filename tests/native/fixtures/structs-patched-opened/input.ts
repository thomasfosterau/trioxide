// The prototypes that code sees which gets instances of classes that extend each other.
class Shape {
  name: string;
  constructor(name: string) {
    this.name = name;
  }
  describe(): string {
    return `${this.name} ${this.kind}`;
  }
  get kind(): string {
    return 'shape';
  }
}
class Square extends Shape {
  side: number;
  constructor(side: number) {
    super('square');
    this.side = side;
  }
  area(): number {
    return this.side ** 2;
  }
}
class Tile extends Square {
  describe(): string {
    return `[${super.describe()}]`;
  }
}

export function main(): void {
  const square = new Square(2);
  const tile = new Tile(3);
  const unknown: any = [square, tile];
  const chain: string[] = [];
  let at = Object.getPrototypeOf(unknown[1]);
  while (at !== Object.prototype) {
    chain.push(Object.getOwnPropertyNames(at).join());
    at = Object.getPrototypeOf(at);
  }
  console.log(chain.join(' < '), square.area() + tile.area(), tile.describe());
  console.log(Object.getPrototypeOf(Object.getPrototypeOf(tile)) === Object.getPrototypeOf(square));
}
