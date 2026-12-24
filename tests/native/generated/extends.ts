// Classes that extend each other are one struct with the number of the class.
export abstract class Shape {
  next: Shape | null = null;
  constructor(public x: number) {}
  abstract area(): number;
  move(by: number): number {
    this.x += by;
    return this.x;
  }
}

class Square extends Shape {
  constructor(
    x: number,
    public side: number,
  ) {
    super(x);
  }
  area(): number {
    return this.side * this.side;
  }
}

class Tile extends Square {
  area(): number {
    return super.area() + 1;
  }
}

export function run(count: number): number {
  let last: Shape | null = null;
  for (let index = 0; index < count; index++) {
    const shape: Shape = index % 2 ? new Square(index, 2) : new Tile(index, 3);
    shape.next = last;
    last = shape;
  }
  let total = 0;
  for (let shape = last; shape; shape = shape.next) {
    total += shape.area() + shape.move(1);
    if (shape instanceof Tile) total += shape.side;
  }
  return total;
}

console.log(run(10));
