// A `new` that the analysis resolves to one class makes the object and calls its constructor as a
// Rust function.

class Point {
  constructor(public x: number, public y: number) {}
}
class Box {
  readonly items: unknown[] = [];
  label;
  constructor(item: unknown, label?: string) {
    if (item === null) return;
    this.items.push(item);
    this.label = label ?? 'none';
  }
}

// These still go through the class's object.
class Replaces {
  constructor(other: object | null) {
    if (other) return other;
  }
}
class Child extends Point {
  constructor() {
    super(1, 2);
  }
}
class Counts {
  count;
  constructor() {
    this.count = arguments.length;
  }
}
const pick = (first: boolean) => (first ? Point : Box);

let x = 1;
const shapes = [new Point(x, (x += 1)), new Box(x, 'a'), new Box(null)];
console.log(shapes, new Replaces(shapes), new Child(), new Counts(), new (pick(x > 1))(1, 2));
