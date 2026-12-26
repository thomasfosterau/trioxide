// Setters of classes that are structs, and assignments that read and write a property.
class Point {
  constructor(
    public x: number,
    public y: number,
  ) {}
}

class Clamped {
  #value = 0;
  writes = 0;
  constructor(
    readonly most: number,
    value: number,
  ) {
    this.value = value;
  }
  get value(): number {
    return this.#value;
  }
  set value(value: number) {
    this.writes++;
    this.#value = Math.min(value, this.most);
  }
  get #half() {
    return this.#value / 2;
  }
  set #half(value: number) {
    this.value = value * 2;
  }
  halve(): number {
    return (this.#half /= 2);
  }
}

// One setter overrides another, and a third class inherits it.
class Shape {
  protected text = '';
  origin: Point = new Point(0, 0);
  #next: Point | undefined;
  get name(): string {
    return this.text;
  }
  set name(name: string) {
    this.text = name;
  }
  get next(): Point | undefined {
    return this.#next;
  }
  set next(next: Point | undefined) {
    this.#next = next;
  }
}
class Loud extends Shape {
  override get name(): string {
    return `${this.text}!`;
  }
  override set name(name: string) {
    this.text = name.toUpperCase();
  }
}
class Louder extends Loud {}

// One that only has a setter.
class Log {
  readonly lines: string[] = [];
  set line(line: string) {
    this.lines.push(line);
  }
}

const log = new Log();
function note(text: string): number {
  log.line = text;
  return text.length;
}

function maybe(shape: Shape | null, name: string): string {
  try {
    shape!.name = `${name}${note(name)}`;
    return shape!.name;
  } catch (error) {
    return String(error);
  }
}

export function main() {
  const clamped = new Clamped(10, 4);
  clamped.value += 3;
  const before = clamped.value++;
  const after = ++clamped.value;
  console.log(before, after, clamped.value, (clamped.value = 20), clamped.value, clamped.writes);
  console.log(clamped.halve(), clamped.value, clamped.value-- + clamped.value);
  clamped.value ||= 7;
  clamped.value &&= 0;
  clamped.value ||= 2;
  console.log(clamped.value, clamped.writes);

  for (const shape of [new Shape(), new Loud(), new Louder()]) {
    shape.name = 'a';
    shape.name += 'b';
    console.log(shape.name, maybe(shape, 'c'), (shape.name = 'd').length);
  }
  console.log(maybe(null, 'none'));

  const shape = new Loud();
  shape.next ??= new Point(1, 2);
  shape.next ??= new Point(3, note('never'));
  shape.next.x += 5;
  const set = (shape.next = new Point(shape.next.x, 9));
  console.log(shape.next.x, shape.next.y, set === shape.next);
  shape.next = undefined;
  console.log(shape.next?.x, log.lines.join());

  let total = 0;
  const counter = new Clamped(Infinity, 0);
  for (let i = 0; i < 1000; i++) {
    counter.value = counter.value + i;
    counter.value -= 1;
    total += counter.value;
  }
  console.log(total, counter.value);
}
