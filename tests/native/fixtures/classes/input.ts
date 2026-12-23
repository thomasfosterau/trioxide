// Classes: fields, private names, accessors, statics, inheritance, `super`, `new.target`.

const log: string[] = [];
const note = (text: string) => (log.push(text), text);

class Base {
  static count = 0;
  static #registry: Base[] = [];
  static {
    this.count = 10;
    note("static block " + this.name);
  }
  name = note("field name");
  #secret = 1;
  ["computed" + 1] = "yes";
  constructor(readonly id: number, protected tag = "t") {
    Base.count++;
    Base.#registry.push(this);
    note(`new.target ${new.target.name}`);
  }
  get secret() {
    return this.#secret;
  }
  set secret(value: number) {
    this.#secret = value * 2;
  }
  #hidden() {
    return `hidden ${this.#secret}`;
  }
  reveal() {
    return this.#hidden();
  }
  static has(value: object) {
    return #secret in value;
  }
  static get registry() {
    return Base.#registry.length;
  }
  describe(): string {
    return `Base(${this.id}, ${this.tag})`;
  }
  *[Symbol.iterator]() {
    yield this.id;
    yield* [this.tag, this.name];
  }
}

class Derived extends Base {
  extra = this.id * 2;
  arrow = () => this.extra;
  constructor(id: number) {
    note("before super");
    super(id, "derived");
    note("after super");
  }
  override describe() {
    return `Derived:${super.describe()}`;
  }
  static override has(value: object) {
    return super.has(value) && value instanceof Derived;
  }
  get secret() {
    return super.secret + 100;
  }
  set secret(value: number) {
    super.secret = value + 1;
  }
}

class Implicit extends Derived {}

abstract class Shape {
  abstract area(): number;
  toString() {
    return `${this.constructor.name} ${this.area().toFixed(2)}`;
  }
}
class Circle extends Shape {
  constructor(private r: number) {
    super();
  }
  area() {
    return Math.PI * this.r ** 2;
  }
}

function Old(this: any, x: number) {
  this.x = x;
}
Old.prototype.double = function (this: any) {
  return this.x * 2;
};
class FromOld extends (Old as any) {
  triple() {
    return (this as any).x * 3;
  }
}

class Counter {
  static #n = 0;
  static next = () => ++Counter.#n;
  static async later() {
    return Counter.#n;
  }
  static *walk() {
    for (let i = 0; i < Counter.#n; i++) yield i;
  }
  accessorLess = 1;
  "quoted key" = 2;
  42 = "number key";
}

class MyArray extends Array<number> {
  sum() {
    return this.reduce((a, b) => a + b, 0);
  }
}
class MyError extends Error {
  code = 7;
  constructor(message: string, options?: ErrorOptions) {
    super(message, options);
    this.name = "MyError";
  }
}

function attempt(action: () => unknown) {
  try {
    return action();
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
}

export async function main() {
  const base = new Base(1);
  const derived = new Derived(2);
  console.log(log.join("\n"));
  console.log(base, derived);
  console.log(base.secret, (base.secret = 4), base.secret, base.reveal());
  console.log(derived.secret, (derived.secret = 4), derived.secret, derived.reveal());
  console.log(derived.describe(), derived.arrow(), [...derived]);
  console.log(Base.has(base), Base.has({}), Derived.has(base), Derived.has(derived));
  console.log(Base.count, Derived.count, Base.registry, Derived.registry);
  console.log(new Implicit(3).describe(), new Implicit(4) instanceof Base, Implicit.name, Implicit.length);
  console.log(String(new Circle(2)), Object.getPrototypeOf(Circle) === Shape);
  const old = new FromOld(5) as any;
  console.log(old.double(), old.triple(), old);
  console.log(Counter.next(), Counter.next(), await Counter.later(), [...Counter.walk()]);
  console.log(new Counter());
  const list = MyArray.from([1, 2, 3]) as MyArray;
  console.log(list, list.sum(), list.map((x) => x * 2) instanceof MyArray, list.filter((x) => x > 1).length);
  const error = new MyError("bad", { cause: "why" });
  console.log(error.name, error.message, error.code, error.cause, error instanceof MyError, error instanceof Error);
  console.log(Object.prototype.toString.call(error), String(error));
  console.log(attempt(() => (Base as any)(1)));
  console.log(attempt(() => (Base.prototype as any).reveal.call({})));
  console.log(attempt(() => (base as any).missing()));
  console.log(attempt(() => new (class extends Base { constructor() { if (Math.random() < 2) return; super(1); } })()));
  console.log(attempt(() => new (class extends (null as any) {})()));
  console.log(attempt(() => class extends (5 as any) {}));
  console.log(attempt(() => { try { (Base as any).prototype = {}; } catch (error) { return (error as Error).name; } }));
  const Anonymous = class {};
  const Named = class Inner { static self = () => Inner; };
  console.log(Anonymous.name, Named.name, Named.self() === Named, (class {}).name === "");
  console.log(Object.getOwnPropertyNames(Derived.prototype), Object.getOwnPropertyNames(Base));
  console.log(Object.getOwnPropertyDescriptor(Base.prototype, "secret"), Object.keys(base));
  const { describe } = derived;
  console.log(attempt(() => describe.call(undefined as any)));
  const mixin = <T extends new (...args: any[]) => object>(C: T) => class extends C { mixed = true; };
  console.log(new (mixin(Circle))(1), mixin(Circle).name);
}
