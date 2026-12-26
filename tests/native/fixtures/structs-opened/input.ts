// Instances of a class that also go to code that doesn't know them.
class Point {
  x: number;
  y: number;
  label = 'p';
  other: Point | null = null;
  #moves = 0;

  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }

  get length(): number {
    return Math.sqrt(this.x * this.x + this.y * this.y);
  }

  set length(value: number) {
    const factor = value / this.length;
    this.x *= factor;
    this.y *= factor;
  }

  move(dx: number, dy: number): this {
    this.x += dx;
    this.y += dy;
    this.#moves++;
    return this;
  }

  moves(): number {
    return this.#moves;
  }

  same(point: Point): boolean {
    return this === point || (this.x === point.x && this.y === point.y);
  }
}

function describe(value: any): string {
  const keys = Object.keys(value).join();
  return `${typeof value} ${keys} ${JSON.stringify(value)}`;
}

function isPoint(value: unknown): boolean {
  return value instanceof Point;
}

export function main(): void {
  const point = new Point(3, 4);
  console.log(describe(point));
  console.log(point.length, point.moves());
  const unknown: any = [point, 'text', 5, null];
  unknown[0].move(1, 1);
  unknown[0].x += 10;
  console.log(point.x, point.y, point.moves());
  console.log(unknown[0] === point, unknown.map(isPoint).join(), unknown.includes(point));
  unknown[0].length = 10;
  console.log(point.length.toFixed(3), unknown[0].length.toFixed(3));
  const other = new Point(1, 2);
  point.other = other;
  console.log(unknown[0].other === other, unknown[0].other.other);
  other.other = point;
  console.log(unknown[0].other.other === point, point.same(other), unknown[0].same(unknown[0]));
  console.log(unknown[0]);
  console.log(Object.entries(unknown[0].other).length, 'x' in unknown[0], 'move' in unknown[0]);
  for (const key in unknown[0]) console.log(key);
  unknown[0].extra = 'more';
  console.log((point as any).extra, Object.keys(point).join());
  const copy = { ...unknown[0], other: null };
  console.log(JSON.stringify(copy));
  const names = new Map<unknown, string>([[point, 'first']]);
  console.log(names.get(unknown[0]), names.get(other));
  const weak = new WeakMap<object, string>();
  weak.set(point, 'weak');
  console.log(weak.get(unknown[0]));
  const move = unknown[0].move;
  try {
    move(1, 2);
  } catch (error) {
    console.log((error as Error).name);
  }
  console.log(move.call(other, 5, 5) === other, other.x, move.name, move.length);
  console.log(Object.getPrototypeOf(unknown[0]) === Object.getPrototypeOf(other));
  console.log(Object.getOwnPropertyNames(Object.getPrototypeOf(point)).join());
}
