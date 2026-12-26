// Instances of classes that extend others, which also go to code that doesn't know them.
abstract class Shape {
  name: string;
  tags: string[] = [];
  #uses = 0;
  constructor(name: string) { this.name = name; }
  abstract area(): number;
  use(): this { this.#uses++; return this; }
  uses(): number { return this.#uses; }
  describe(): string { return `${this.name} ${this.area().toFixed(2)}`; }
  get kind(): string { return 'shape'; }
}
class Circle extends Shape {
  radius: number;
  constructor(radius: number) { super('circle'); this.radius = radius; }
  area(): number { return Math.PI * this.radius ** 2; }
  grow(by: number): Circle { this.radius += by; return this; }
}
class Square extends Shape {
  side: number;
  constructor(side: number, name = "square") { super(name); this.side = side; }
  area(): number { return this.side ** 2; }
  describe(): string { return `[${super.describe()}]`; }
  get kind(): string { return `square ${super.kind}`; }
}
class Tile extends Square {
  neighbour: Shape | undefined = undefined;
  use(): this { this.side++; return super.use(); }
}
class Emitter<T> {
  protected listeners = new Set<(value: T) => void>();
  subscribe(listener: (value: T) => void): () => void {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  }
  count(): number { return this.listeners.size; }
}
class Counter extends Emitter<number> {
  value = 0;
  set(value: number): void { this.value = value; this.listeners.forEach((it) => it(value)); }
}
function show(value: any): string {
  const names: string[] = [];
  for (const key in value) names.push(key);
  return `${value.name}/${value.kind}/${names}/${value.describe()}/${value.uses()}`;
}
// Only its constructor assigns to it.
class Point {
  readonly x: number;
  constructor(x: number) { this.x = x; Object.freeze(this); }
  moved(by: number): Point { return new Point(this.x + by); }
}
function tryToSet(value: any): string {
  try { value.x = 9; return 'set'; } catch (error) { return (error as Error).message; }
}
function isSquare(value: unknown): boolean { return value instanceof Square; }
export function main(): void {
  const circle = new Circle(1);
  const square = new Square(2);
  const tile = new Tile(3, 'tile');
  const shapes: Shape[] = [circle, square, tile.use()];
  let total = 0;
  for (const shape of shapes) total += shape.use().area();
  console.log(total.toFixed(3));
  const unknown: any = JSON.parse('[]');
  for (const shape of shapes) unknown.push(shape);
  console.log(unknown.map(show).join('\n'));
  console.log(unknown.map(isSquare).join(), unknown.map((it: any) => it instanceof Shape).join(), unknown[2] instanceof Tile, unknown[1] instanceof Tile);
  unknown[0].grow(1).name += '!';
  unknown[2].neighbour = circle;
  console.log(circle.describe(), tile.neighbour === circle, tile.neighbour?.uses());
  console.log(JSON.stringify(unknown), Object.keys(square).join());
  console.log(unknown);
  unknown[2].extra = 1;
  console.log(Object.keys(tile).join(), 'radius' in unknown[1], unknown[1].radius);
  const counter = new Counter();
  const seen: number[] = [];
  const stop = counter.subscribe((it) => { seen.push(it); });
  const anyCounter: any = [counter][0];
  counter.set(1); anyCounter.set(2); stop(); counter.set(3);
  console.log(seen.join(), counter.count(), Object.keys(anyCounter).join(), anyCounter.value);
  console.log(square.kind, tile.kind, unknown[1].kind);
  const point = new Point(1);
  const setters: any = { tryToSet };
  console.log(setters[['tryTo', 'Set'].join('')](point), point.moved(2).x, point.x, Object.isFrozen(point));
}
