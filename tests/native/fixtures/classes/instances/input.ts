// Instances start with the fields whose values are known, all at once. What they look like, and
// what later fields and constructors see, stays the same.
const log: string[] = [];
const note = <T>(text: string, value: T): T => {
  log.push(text);
  return value;
};

class Plain {
  a = 1;
  b = 'two';
  c: unknown;
  d = null;
}
class Mixed {
  a = 1;
  seen = Object.keys(this).join();
  b = note('b', 2);
  #secret = 3;
  c = this.#read() + this.a;
  a2 = 4;
  #read(): number { return this.#secret; }
}
class Twice {
  x = 1;
  y = 2;
  // The later one wins, in the place of the first.
  [String('x')] = 3;
}
class Indexed {
  b = 'b';
  2 = 'two';
  1 = 'one';
  ['computed'] = 'c';
}
class Child extends Plain {
  b = 'child';
  e = 5;
  constructor(readonly f: number) {
    super();
    this.a += f;
  }
}
class Setter {
  set x(value: number) { log.push(`setter ${value}`); }
}
class Shadows extends Setter {
  // Defined, not assigned.
  // @ts-expect-error An accessor in the base class.
  x = 1;
}

function describe(value: object): string {
  const properties = Object.entries(Object.getOwnPropertyDescriptors(value));
  return properties
    .map(([key, it]) => `${key}=${String(it.value)}${it.writable}${it.enumerable}${it.configurable}`)
    .join(' ');
}

export function main(): void {
  for (let round = 0; round < 2; round++) {
    const values = [new Plain(), new Mixed(), new Twice(), new Indexed(), new Child(round), new Shadows()];
    for (const value of values) {
      console.log(value, describe(value), Object.getPrototypeOf(value) === value.constructor.prototype);
    }
  }
  console.log(log.join());

  // Instances don't share what they start with.
  const [first, second] = [new Plain(), new Plain()];
  first.a = 10;
  delete (first as Partial<Plain>).b;
  Object.defineProperty(first, 'c', { get: () => 'got', configurable: true });
  console.log(describe(first), first.c, '|', describe(second));
  Object.freeze(second);
  console.log(describe(new Plain()), Object.isFrozen(new Plain()));

  // Other constructors choose the prototype.
  function Other(): void {}
  Other.prototype = { other: true };
  const other = Reflect.construct(Plain, [], Other);
  console.log(other.other, other instanceof Plain, describe(other));
  const bound = Reflect.construct(Plain, [], (() => {}).bind.call(Other as () => void, null));
  console.log(Object.getPrototypeOf(bound) === Object.prototype);
  const proxied = new Proxy(Child, {
    get: (target, key, receiver) => (log.push(String(key)), Reflect.get(target, key, receiver)),
  });
  console.log(new proxied(3), log.slice(-1)[0]);
  try {
    (Plain as any).prototype = {};
  } catch (error) {
    console.log((error as Error).name);
  }
  Object.setPrototypeOf(Plain.prototype, { late: 'late' });
  console.log((new Plain() as any).late, (new Child(1) as any).late);
}
