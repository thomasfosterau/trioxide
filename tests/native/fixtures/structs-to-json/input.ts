// Classes with a `toJSON` that stay structs when `JSON.stringify` writes them.

class Money {
  constructor(readonly cents: number) {}
  plus(other: Money): Money {
    return new Money(this.cents + other.cents);
  }
  toJSON(): number {
    return this.cents / 100;
  }
}

class Id {
  constructor(private readonly value: string) {}
  same(other: Id): boolean {
    return other.value === this.value;
  }
  toJSON(): string {
    return this.value;
  }
}

class Item {
  constructor(
    readonly id: Id,
    public price: Money,
    public note?: Money,
  ) {}
}

// Its `toJSON` makes an object, with others that have one.
class Order {
  private items: Item[] = [];
  add(item: Item): this {
    this.items.push(item);
    return this;
  }
  total(): Money {
    return this.items.reduce((sum, item) => sum.plus(item.price), new Money(0));
  }
  toJSON() {
    return { kind: 'order', count: this.items.length, total: this.total(), items: this.items };
  }
}

// Not each one is written.
class Secret {
  constructor(
    public isShown: boolean,
    public text: string,
  ) {}
  toJSON(): string | undefined {
    return this.isShown ? this.text : undefined;
  }
}

class Shape {
  constructor(public name: string) {}
  area(): number {
    return 0;
  }
}
class Circle extends Shape {
  constructor(public radius: number) {
    super('circle');
  }
  override area(): number {
    return 3 * this.radius * this.radius;
  }
  toJSON() {
    return { name: this.name, area: this.area() };
  }
}
class Dot extends Circle {
  constructor() {
    super(0);
  }
  override toJSON() {
    return { name: 'dot', area: -1 };
  }
}

class Failing {
  constructor(public message: string) {}
  toJSON(): number {
    throw new Error(this.message);
  }
}

// It gets the key.
class Keyed {
  constructor(public size: number) {}
  toJSON(key: string): string {
    return `${key}:${this.size}`;
  }
}

// JSON writes the other one as it is, without its `toJSON`.
class Inner {
  constructor(public cents: number) {}
  toJSON(): number {
    return -this.cents;
  }
}
class Wrapper {
  constructor(public inner: Inner) {}
  toJSON(): Inner {
    return this.inner;
  }
}

class Self {
  count = 0;
  toJSON(): this {
    this.count++;
    return this;
  }
}

export function main(): void {
  const price = new Money(250);
  console.log(JSON.stringify(price), JSON.stringify([price, price.plus(price)]));
  console.log(JSON.stringify({ price, none: null }, null, 2));

  const id = new Id('a"1');
  const order = new Order().add(new Item(id, price)).add(new Item(new Id('b'), price, new Money(5)));
  console.log(JSON.stringify(order), id.same(new Id('b')));
  console.log(JSON.stringify([order], null, ' '));

  const secrets = [new Secret(true, 'shown'), new Secret(false, 'hidden')];
  console.log(JSON.stringify(secrets));
  for (const secret of secrets) {
    const text = JSON.stringify(secret) as string | undefined;
    console.log(text === undefined, text?.length, JSON.stringify({ secret, last: 1 }));
  }

  const shapes = [new Shape('none'), new Circle(2), new Dot()];
  console.log(JSON.stringify(shapes), shapes.map((shape) => shape.area()).join());

  const failing = new Failing('no');
  try {
    console.log(JSON.stringify({ failing }), failing.message);
  } catch (error) {
    console.log((error as Error).message);
  }

  const keyed = new Keyed(3);
  console.log(JSON.stringify(keyed), JSON.stringify({ keyed }), JSON.stringify([keyed]), keyed.size);
  const wrapper = new Wrapper(new Inner(7));
  console.log(JSON.stringify(wrapper), JSON.stringify([wrapper]), wrapper.inner.cents);
  const self = new Self();
  console.log(JSON.stringify(self), JSON.stringify([self, self]), self.count);
  console.log(price, order.total());
}
