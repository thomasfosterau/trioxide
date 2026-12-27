/** Private fields that `JSON.stringify` couldn't write as they are. */
class Cart {
  private readonly lines = new Map<string, { sku: string; quantity: number }>();
  private readonly listeners = new Set<(cart: Cart) => void>();
  subscribe(listener: (cart: Cart) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }
  add(sku: string, quantity = 1): this {
    const line = this.lines.get(sku);
    if (line) line.quantity += quantity;
    else this.lines.set(sku, { sku, quantity });
    for (const listener of this.listeners) listener(this);
    return this;
  }
  toJSON() {
    return { lines: [...this.lines.values()], count: this.lines.size };
  }
}

abstract class Shape {
  protected readonly seen = new Map<string, number>();
  constructor(readonly name: string) {}
  abstract toJSON(): { kind: string; size: number };
}
class Circle extends Shape {
  constructor(private readonly radius: number) {
    super("circle");
    this.seen.set("radius", radius);
  }
  toJSON() {
    return { kind: this.name, size: this.radius * this.seen.size };
  }
}
class Square extends Shape {
  constructor(private readonly side: number) {
    super("square");
  }
  toJSON() {
    return { kind: this.name, size: this.side ** 2 };
  }
}

export function main(): void {
  let changes = 0;
  const cart = new Cart();
  const stop = cart.subscribe(() => changes++);
  cart.add("a").add("b", 2).add("a", 3);
  stop();
  cart.add("c");
  console.log(changes, JSON.stringify(cart), JSON.stringify({ carts: [cart] }, null, 1).length);
  const shapes: Shape[] = [new Circle(2), new Square(3)];
  console.log(JSON.stringify(shapes));
}
