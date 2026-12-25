// The `length` of functions whose parameters have default values, and what else their objects have.
class Point {
  constructor(
    readonly x: number,
    readonly y = 0,
  ) {}
  plus(other: Point, times = 1): Point {
    return new Point(this.x + other.x * times, this.y + other.y * times);
  }
}
class Named extends Point {
  readonly name: string;
  constructor(name = 'none', x = 1) {
    super(x);
    this.name = name;
  }
}
function first(a = 1, b: number, c?: number): number {
  return a + b + (c ?? 0);
}
const arrow = (a: number, { b } = { b: 1 }, c: number): number => a + b + c;
function counted(a: number, b = 2): string {
  return `${arguments.length} ${a} ${b} ${arguments[1]}`;
}
function shadowed(a = 1): number {
  var a = a + 1;
  return a;
}
function sees(a: () => number, b = 5): number {
  return a() + b;
}

export function main(): void {
  const all: Function[] = [Point, Named, Point.prototype.plus, first, arrow, counted, shadowed, sees];
  console.log(...all.map((it) => `${it.name}:${it.length}`));
  console.log(new Named().plus(new Point(2, 3), 2), new Named('n', 5));
  console.log(first(undefined, 2), first(2, 3, 4), arrow(1, undefined, 3), arrow(1, { b: 2 }, 3));
  console.log(counted(1), counted(1, 3), shadowed(), shadowed(5), sees(() => 1));
}
