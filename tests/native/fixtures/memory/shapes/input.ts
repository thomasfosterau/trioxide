// Objects made by the same code share their keys. Changing one must not show in the others.
export function main(): void {
  const make = (i: number): any => ({ a: i, b: i + 1, c: i + 2 });

  const untouched = make(0);
  const changes: [string, (object: any) => void][] = [
    ["delete and add", (o) => { delete o.a; o.a = "again"; }],
    ["read only", (o) => { Object.defineProperty(o, "b", { writable: false }); }],
    ["hidden", (o) => { Object.defineProperty(o, "b", { enumerable: false }); }],
    ["accessor", (o) => { Object.defineProperty(o, "c", { get() { return this.a * 10; } }); }],
    ["frozen", (o) => { Object.freeze(o); }],
    ["sealed", (o) => { Object.seal(o); }],
    ["not extensible", (o) => { Object.preventExtensions(o); }],
    ["index", (o) => { o[2] = "two"; o[1] = "one"; o.d = "d"; }],
    ["symbol", (o) => { o[Symbol("s")] = 1; o.d = "d"; }],
    ["prototype", (o) => { Object.setPrototypeOf(o, { d: "inherited" }); }],
  ];
  for (const [name, change] of changes) {
    const object = make(5);
    change(object);
    const outcome: unknown[] = [];
    for (const key of ["a", "b", "c", "d"]) {
      try {
        object[key] = `new ${key}`;
        outcome.push(object[key]);
      } catch (error) {
        outcome.push((error as Error).message);
      }
    }
    console.log(name, outcome, Reflect.ownKeys(object), JSON.stringify(object));
    console.log(Object.getOwnPropertyDescriptors(object));
  }
  console.log(untouched, make(1), Object.isFrozen(make(1)));

  // The same keys in another order.
  console.log(Object.keys({ x: 1, y: 2 }), Object.keys({ y: 2, x: 1 }));

  // An inherited setter or read-only property still decides what an assignment does.
  class Base {
    log: string[] = [];
    set watched(value: number) { this.log.push(`watched ${value}`); }
  }
  class Derived extends Base { own = 1; }
  const derived: any = new Derived();
  derived.watched = 3;
  derived.fresh = 4;
  console.log(derived, Object.hasOwn(derived, "watched"));
  const locked = Object.create(Object.freeze({ fixed: 1 }));
  try {
    locked.fixed = 2;
  } catch (error) {
    console.log((error as Error).message);
  }

  // Many keys, and keys that are data.
  const big: Record<string, number> = {};
  for (let i = 0; i < 300; i++) big[`key${i}`] = i;
  for (let i = 0; i < 300; i += 3) delete big[`key${i}`];
  big.key0 = -1;
  console.log(Object.keys(big).length, big.key299, big.key3, Object.keys(big).at(-1));
  let sum = 0;
  for (let i = 0; i < 2000; i++) {
    const entry: Record<string, number> = { [`id${i}`]: i, value: 1 };
    sum += entry[`id${i}`] + entry.value;
  }
  console.log(sum);

  // An object that is replaced while it frees what it held.
  let chain: any = { next: null };
  for (let i = 0; i < 1000; i++) chain = { next: chain };
  chain.next = null;
  console.log(chain);
}
