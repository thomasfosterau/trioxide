function attempt(run: () => unknown): unknown {
  try {
    return run();
  } catch (error) {
    return String(error);
  }
}

class Point {
  constructor(
    public x: number,
    public y: number,
  ) {}
  get [Symbol.toStringTag](): string {
    return "Point";
  }
}

/** What a serialiser asks about any value. */
function described(value: unknown): string {
  const type = Object.prototype.toString.call(value).slice(8, -1);
  if (Array.isArray(value)) return `${type} of ${value.length}`;
  if (Object(value) !== value) return type;
  const prototype = Object.getPrototypeOf(value);
  const isPlain =
    prototype === Object.prototype || prototype === null || Object.getPrototypeOf(prototype) === null;
  return `${type} ${isPlain} ${Object.keys(value as object)} ${Object.getOwnPropertySymbols(value).length}`;
}

/** Functions of `Object` and `Array` on values of any kind. */
export function main(): void {
  const key = Symbol("key");
  const hidden = Object.defineProperty({ b: 2, a: 1, 7: 0 }, "hidden", { value: 3 });
  const values: unknown[] = [
    undefined, null, 1, "text", true, 10n, key, [1, 2], hidden, new Point(1, 2), new Map(), /a/g,
    new Date(0), Object.create(null), () => 1, { [key]: 1 }, new Error("no"), new Proxy([], {}),
  ];
  for (const value of values) console.log(described(value), Boolean(value), String(value !== null));

  for (const value of [hidden, "héy", 5, [1, , 3]] as object[]) {
    console.log(Object.keys(value), Object.values(value), Object.entries(value));
    console.log(Object.getOwnPropertyNames(value), Object.hasOwn(value, "hidden"), Object.hasOwn(value, 0));
    console.log(Object.prototype.hasOwnProperty.call(value, "length"), Object.getPrototypeOf(value) === Object.prototype);
  }
  console.log(attempt(() => Object.keys(null!)), attempt(() => Object.values(undefined!)));
  console.log(attempt(() => Object.getPrototypeOf(null) === null), attempt(() => Object.hasOwn(null!, "a")));
  console.log(attempt(() => Object.prototype.hasOwnProperty.call(undefined, "a")));

  const seen: string[] = [];
  const proxy = new Proxy({ a: 1, b: 2 }, {
    ownKeys: (target) => (seen.push("ownKeys"), Reflect.ownKeys(target)),
    getPrototypeOf: () => (seen.push("parent"), Point.prototype),
    getOwnPropertyDescriptor: (target, name) => (seen.push(String(name)), Reflect.getOwnPropertyDescriptor(target, name)),
  });
  console.log(Object.entries(proxy), Object.getPrototypeOf(proxy) === Point.prototype, Object.hasOwn(proxy, "c"), seen);
}
