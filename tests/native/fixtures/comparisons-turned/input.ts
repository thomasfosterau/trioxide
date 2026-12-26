// Comparisons as minifiers write them, with the constant first, and `instanceof`.

const values: any[] = [undefined, null, 0, -0, NaN, "", "0", "text", false, true, 5n, {}, [], () => {}, Symbol("s")];

function tests(x: any): unknown[] {
  return [
    null == x, null != x, null === x, null !== x,
    void 0 == x, void 0 !== x, void 0 === x,
    "string" == typeof x, "function" != typeof x, "object" === typeof x, "undefined" !== typeof x, "symbol" == typeof x,
    "text" == x, "" === x, "0" != x, 0 === x, !0 === x, false != x, 5n == x, 1 / 0 === x,
  ];
}

const order: string[] = [];
const noted = (name: string, value: unknown): any => (order.push(name), value);

class Base {}
class Derived extends Base {}
function Old() {}
Old.prototype = Object.create(Derived.prototype);

export function main(): void {
  for (const value of values) console.log(tests(value).map(Number).join(""));
  console.log("a" == noted("one", "a"), noted("two", 1) == noted("three", 1), order);
  console.log("undefined" == typeof (globalThis as any).missing, "undefined" == typeof (missing as any));

  const old = new (Old as any)();
  const chain: any[] = [new Base(), new Derived(), old, Object.create(null), null, 1, new Proxy(new Derived(), {})];
  for (const value of chain) {
    console.log(value instanceof Base, value instanceof Derived, value instanceof (Old as any), value instanceof Object);
  }
  let seen = 0;
  const watched = new Proxy({}, { getPrototypeOf: () => (seen++, Derived.prototype) });
  console.log(Object.create(watched) instanceof Base, seen);
  let deep: object = new Derived();
  for (let i = 0; i < 100; i++) deep = Object.create(deep);
  console.log(deep instanceof Base, deep instanceof Map, Derived.bind(null) instanceof Function, new Derived() instanceof Derived.bind(null));
  try {
    const target: any = () => {};
    target.prototype = 1;
    console.log({} instanceof target);
  } catch (error) {
    console.log((error as Error).name);
  }
}

declare const missing: unknown;
