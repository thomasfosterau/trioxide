// `await Promise.all([…])` of calls of async functions, whose promises nothing else sees.
class User {
  constructor(
    readonly name: string,
    public score: number,
  ) {}
  describe(): string {
    return `${this.name}:${this.score}`;
  }
}

class Order {
  constructor(
    readonly user: User,
    readonly total: number,
  ) {}
}

const log: string[] = [];
const note = (text: string) => {
  log.push(text);
};
const flush = (title: string) => {
  console.log(title, log.join(' '));
  log.length = 0;
};

async function ticks(count: number, name: string): Promise<string> {
  for (let i = 0; i < count; i++) {
    note(`${name}${i}`);
    await null;
  }
  return name;
}

async function loadUser(name: string, delay: number): Promise<User> {
  await ticks(delay, name);
  return new User(name, delay * 10);
}

async function loadOrder(user: User): Promise<Order> {
  await null;
  return new Order(user, user.score + 1);
}

async function count(value: number): Promise<number> {
  await null;
  return value * 2;
}

// Never suspends.
async function now(value: number): Promise<number> {
  return value + 1;
}

async function maybe(value: number): Promise<User | undefined> {
  await null;
  return value > 0 ? new User('some', value) : undefined;
}

async function nothing(): Promise<void> {
  await null;
  note('nothing');
}

async function fails(after: number, message: string): Promise<number> {
  await ticks(after, message);
  throw new Error(message);
}

async function failsNow(message: string): Promise<number> {
  throw new RangeError(message);
}

async function anything(value: unknown): Promise<any> {
  await null;
  return value;
}

class Store {
  #base: number;
  constructor(base: number) {
    this.#base = base;
  }
  async read(by: number): Promise<number> {
    await null;
    return this.#base + by;
  }
  async both(): Promise<number> {
    const [a, b] = await Promise.all([this.read(1), this.read(2)]);
    return a * b;
  }
}

class Shape {
  async area(): Promise<number> {
    return 0;
  }
}
class Square extends Shape {
  constructor(readonly side: number) {
    super();
  }
  override async area(): Promise<number> {
    await null;
    return this.side ** 2;
  }
}
class Circle extends Shape {
  constructor(readonly radius: number) {
    super();
  }
  override async area(): Promise<number> {
    return 3 * this.radius ** 2;
  }
}

async function instances() {
  const [ada, bob] = await Promise.all([loadUser('ada', 3), loadUser('bob', 1)]);
  ada.score += bob.score;
  console.log(ada.describe(), bob.describe());
  const [order, number, text] = await Promise.all([loadOrder(ada), count(21), ticks(2, 't')]);
  console.log(order.user === ada, order.total, number, text);
  const users = await Promise.all([loadUser('c', 2), loadUser('d', 0), loadUser('e', 1)]);
  let total = 0;
  for (const user of users) total += user.score;
  console.log(users.length, total, users.map((it) => it.describe()).join());
  const [some, none] = await Promise.all([maybe(5), maybe(0)]);
  console.log(some?.describe(), none?.describe());
  flush('instances');
}

async function mixed() {
  const [a, b, c, d] = await Promise.all([count(1), 5, 'text', Promise.resolve(7)]);
  console.log(a, b, c, d);
  const [e, f] = await Promise.all([now(1), now(2)]);
  console.log(e + f);
  const [g, h] = await Promise.all([nothing(), count(4)]);
  console.log(g, h);
  const [i, j, k] = await Promise.all([
    anything({ then: (done: (value: string) => void) => done('thenable') }),
    anything(Promise.resolve([1, 2])),
    { then: (done: (value: string) => void) => done('given') } as unknown as string,
  ]);
  console.log(i, j, k);
  const user = new User('kept', 1);
  const [same, other] = await Promise.all([user, count(3)]);
  console.log(same === user, same.describe(), other);
  console.log(await Promise.all([anything(1), count(2)]));
  flush('mixed');
}

async function methods() {
  const store = new Store(10);
  const [x, y] = await Promise.all([store.read(5), store.both()]);
  console.log(x, y);
  const shapes: Shape[] = [new Square(3), new Circle(2), new Shape()];
  let sum = 0;
  for (const shape of shapes) {
    const [area, two] = await Promise.all([shape.area(), count(1)]);
    sum += area * two;
  }
  console.log(sum);
}

async function errors() {
  const attempt = async (run: () => Promise<unknown>) => {
    try {
      console.log('returned', await run());
    } catch (error) {
      console.log(String(error));
    }
    flush('  after');
  };
  await attempt(async () => (await Promise.all([fails(2, 'late'), fails(1, 'early')])).length);
  await attempt(async () => (await Promise.all([ticks(4, 'slow'), failsNow('at once')])).length);
  await attempt(async () => (await Promise.all([count(1), Promise.reject(new TypeError('given'))])).length);
  await attempt(async () => {
    try {
      const [a, b] = await Promise.all([count(1), fails(0, 'caught')]);
      return a + b;
    } catch {
      return 'handled';
    } finally {
      note('finally');
    }
  });
  await ticks(6, 'rest');
  flush('errors');
}

// Each has to go on at the same time as in Node, compared with others that run.
async function order() {
  const one = async (name: string, depth: number): Promise<number> => {
    if (depth === 0) return 1;
    const [a, b] = await Promise.all([one(`${name}l`, depth - 1), one(`${name}r`, depth - 1)]);
    note(name);
    return a + b;
  };
  const both = [one('x', 3), ticks(12, '.'), one('y', 2)];
  Promise.all([count(1), now(1), 3]).then(() => note('then'));
  await Promise.all([now(1), nothing(), 1]);
  note('here');
  for (const it of both) note(String(await it));
  flush('order');
}

async function* generated() {
  const [a, b] = await Promise.all([count(1), count(2)]);
  yield a;
  yield b;
}

export async function main() {
  await instances();
  await mixed();
  await methods();
  await errors();
  await order();
  for await (const it of generated()) console.log(it);
}
