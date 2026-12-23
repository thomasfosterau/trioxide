// An access remembers where it found its property. Each function here has one access, which
// sees many kinds of objects, and objects that change between two reads.
class A {
  own = 'own';
  method(): string { return 'A.method'; }
  get computed(): string { return `computed ${this.own}`; }
}
class B extends A {
  extra = 1;
  override method(): string { return `B.method > ${super.method()}`; }
}
class C extends A {}

const failure = (run: () => unknown): unknown => {
  try {
    return run();
  } catch (error) {
    return `${(error as Error).name}: ${(error as Error).message}`;
  }
};

export function main(): void {
  const own = (value: any): unknown => failure(() => value.own);
  const method = (value: any): unknown => failure(() => value.method());
  const computed = (value: any): unknown => failure(() => value.computed);
  const length = (value: any): unknown => failure(() => value.length);
  const write = (value: any, to: unknown): unknown => failure(() => { value.own = to; return value.own; });
  const add = (value: any): unknown => failure(() => { value.own += 1; return value.own; });

  const values: any[] = [
    new A(), new B(), new C(), { own: 1 }, { a: 1, own: 2 }, {}, [], 'text', 5, null, undefined,
    Object.create({ own: 'inherited' }), Object.create(null), () => 1, new Map(),
    new Proxy({ own: 'target' }, { get: (target, key) => `proxied ${String(key)}` }),
    { get own() { return 'getter'; } }, new Uint8Array(3), Object.freeze({ own: 'frozen' }),
  ];
  for (let round = 0; round < 2; round++) {
    for (const value of values) {
      console.log(own(value), own(value), method(value), computed(value), length(value));
    }
  }
  for (const value of values) console.log(write(value, 7), write(value, 8), add(value), add(value));

  // A prototype that changes.
  const object: any = new C();
  console.log(method(object), method(object));
  A.prototype.method = () => 'replaced';
  console.log(method(object));
  object.method = () => 'shadowed';
  console.log(method(object));
  delete object.method;
  console.log(method(object));
  Object.setPrototypeOf(object, { method: () => 'other prototype' });
  console.log(method(object));
  Object.setPrototypeOf(object, null);
  console.log(method(object));
  const child: any = new A();
  console.log(method(child));
  Object.defineProperty(A.prototype, 'method', { get: () => () => 'from a getter' });
  console.log(method(child));

  // An own property that changes.
  const plain: any = { own: 1 };
  console.log(own(plain), write(plain, 2));
  Object.defineProperty(plain, 'own', { get: () => 'now a getter', configurable: true });
  console.log(own(plain), write(plain, 3));
  delete plain.own;
  console.log(own(plain), write(plain, 4), own(plain));
  Object.freeze(plain);
  console.log(own(plain), write(plain, 5), own(plain));

  // Writing to an object that inherits the property gives it one of its own.
  const parent = { own: 'parent' };
  const heir: any = Object.create(parent);
  console.log(own(heir), write(heir, 'heir'), parent.own);
  const barred: any = Object.create(Object.freeze({ own: 'fixed' }));
  console.log(own(barred), write(barred, 'no'), Object.keys(barred));

  const list = [1, 2, 3];
  console.log(length(list), list.push(4), length(list));
  list.length = 1;
  console.log(length(list), list);
}
