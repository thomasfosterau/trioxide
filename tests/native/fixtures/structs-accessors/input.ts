// Getters of classes whose instances are structs.

class Heap {
  private items: { cost: number }[] = [];
  static made = 0;

  get size(): number {
    return this.items.length;
  }
  get first(): { cost: number } | undefined {
    return this.items[0];
  }
  push(cost: number): void {
    this.items.push({ cost });
  }
}

class Range {
  #from: number;
  #to: number;
  reads = 0;

  constructor(from: number, to: number) {
    this.#from = from;
    this.#to = to;
  }
  get #width(): number {
    this.reads++;
    return this.#to - this.#from;
  }
  get width(): number {
    return this.#width;
  }
  get label(): string {
    return `${this.#from}..${this.#to}`;
  }
  get middle(): number | undefined {
    if (this.width > 0) return this.#from + this.width / 2;
  }
  get half(): Range {
    return new Range(this.#from, this.#from + this.#width / 2);
  }
}

abstract class Shape {
  abstract get area(): number;
  get text(): string {
    return `${this.name} of ${this.area}`;
  }
  get name(): string {
    return 'shape';
  }
}
class Square extends Shape {
  private side: number;
  constructor(side: number) {
    super();
    this.side = side;
  }
  get area(): number {
    return this.side * this.side;
  }
  get name(): string {
    return 'square';
  }
}
class Circle extends Shape {
  private radius: number;
  constructor(radius: number) {
    super();
    this.radius = radius;
  }
  get area(): number {
    return Math.round(this.radius * this.radius * Math.PI);
  }
  get name(): string {
    return `round ${super.name}`;
  }
}

// These stay objects, as something assigns or lists their properties.
class Celsius {
  degrees = 0;
  get fahrenheit(): number {
    return this.degrees * 1.8 + 32;
  }
  set fahrenheit(value: number) {
    this.degrees = (value - 32) / 1.8;
  }
}
class Only {
  get value(): number {
    return 1;
  }
}

class Failing {
  get value(): number {
    throw new RangeError('no value');
  }
}

export function main() {
  const lines: string[] = [];
  const log = (...values: unknown[]) => {
    lines.push(values.map(String).join(' '));
  };

  const heap = new Heap();
  log(heap.size, heap.first === undefined, heap.first?.cost);
  while (heap.size < 3) heap.push(heap.size * 2 + 1);
  log(heap.size, heap.first?.cost, heap.size === 3 ? 'three' : 'other');

  const range = new Range(2, 10);
  log(range.width, range.label, range.label.length, range.middle, range.reads);
  log(range.half.label, range.half.half.width, range.reads);
  log(new Range(3, 3).middle, (new Range(3, 5).middle ?? 0) + 1);
  const none = [1].length > 1 ? range : undefined;
  log(none?.width, none?.label);

  const shapes: Shape[] = [new Square(3), new Circle(2), new Square(1)];
  let total = 0;
  for (const shape of shapes) {
    total += shape.area;
    log(shape.text, shape.name);
  }
  log(total);

  const day = new Celsius();
  day.fahrenheit = 212;
  log(day.degrees, day.fahrenheit);
  const only = new Only();
  try {
    (only as { value: number }).value = 2;
  } catch (error) {
    log(error instanceof TypeError);
  }
  log(only.value, Object.keys(new Celsius()).join());

  try {
    log(new Failing().value);
  } catch (error) {
    log(error);
  }
  return lines.join('\n');
}
