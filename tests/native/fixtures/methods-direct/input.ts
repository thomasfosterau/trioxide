// Calls of methods that the analysis resolves are calls of Rust functions.

class Tree {
  left: Tree | null = null;
  right: Tree | null = null;
  constructor(public value: number) {}
  insert(value: number): Tree {
    if (value < this.value) {
      if (this.left) this.left.insert(value);
      else this.left = new Tree(value);
    } else if (this.right) this.right.insert(value);
    else this.right = new Tree(value);
    return this;
  }
  sum(): number {
    return this.value + (this.left ? this.left.sum() : 0) + (this.right ? this.right.sum() : 0);
  }
  each(visit: (value: number) => void): void {
    this.left?.each(visit);
    visit(this.value);
    this.right?.each(visit);
  }
  labels(prefix: string): string[] {
    const out: string[] = [];
    this.each((value) => out.push(`${prefix}${value}/${this.value}`));
    return out;
  }
  isBig(limit?: number): boolean {
    return this.value > (limit ?? 10);
  }
  nothing(): void {}
  forever(): number {
    return this.forever() + 1;
  }
}

class Shape {
  area(): number {
    return 0;
  }
  describe(): string {
    return `${this.name()} ${this.area()}`;
  }
  name(): string {
    return 'shape';
  }
  static make(side: number): Shape {
    return new Square(side);
  }
  // Declared to be called on anything, so instances can't be structs.
  self(this: unknown): unknown {
    return this;
  }
}
class Square extends Shape {
  constructor(public side: number) {
    super();
  }
  override area(): number {
    return this.side ** 2;
  }
  override name(): string {
    return `square of ${super.name()}`;
  }
}

const Named = class Inner {
  who(): string {
    return Inner.name + typeof Inner;
  }
  again(): string {
    return new Inner().who();
  }
};

class Order {
  log: string[] = [];
  note(a: unknown, b?: unknown): Order {
    this.log.push(`${String(a)}:${String(b)}`);
    return this;
  }
}

class Patched {
  value(): number {
    return 1;
  }
}

class Replaced {
  value(): number {
    return 1;
  }
}

function effect(order: Order, text: string): string {
  order.note('effect', text);
  return text;
}

function attempt(run: () => unknown): void {
  try {
    console.log(run());
  } catch (error) {
    console.log((error as Error).name, (error as Error).message);
  }
}

export function main(): void {
  const tree = new Tree(8);
  for (const value of [3, 12, 1, 6, 10, 14]) tree.insert(value);
  console.log(tree.sum(), tree.labels('#'), tree.isBig(), tree.isBig(7), tree.nothing());
  attempt(() => tree.forever());
  console.log(tree.sum());

  const shapes = [new Shape(), new Square(3), Shape.make(2)];
  for (const shape of shapes) console.log(shape.describe(), shape.area());
  console.log(new Named().who(), new Named().again());

  let order: Order | null = new Order();
  const first = order;
  order.note(effect(order, 'a'), effect(order, 'b')).note(1).note(2, 3);
  console.log(order.log);
  // The receiver is evaluated before the arguments, and checked before them.
  order.note((order = null));
  console.log(first.log.length, order);
  attempt(() => order!.note(effect(first, 'never')));
  console.log(first.log.at(-1));
  (order as unknown as Order | null)?.note(1);

  // As a value, a method is its object.
  const { note } = first;
  attempt(() => note(1));
  console.log(note === first.note, note.name, note.length, first.note.call(first, 5).log.at(-1));
  attempt(() => new (note as unknown as new () => object)());
  const self = Shape.prototype.self;
  console.log(self.call(1), self.call(undefined));

  const patched = new Patched();
  console.log(patched.value());
  Patched.prototype.value = () => 2;
  console.log(patched.value());
  const replaced = new Replaced();
  console.log(replaced.value());
  (replaced as unknown as { value: unknown }).value = 3;
  attempt(() => replaced.value());
}
