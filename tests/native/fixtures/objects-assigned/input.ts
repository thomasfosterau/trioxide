// `Object.assign` between ordinary objects copies at once what no code can see being copied.

type Any = Record<PropertyKey, any>;

function attempt(name: string, run: () => unknown) {
  try {
    console.log(name, run());
  } catch (error) {
    console.log(name, (error as Error).name);
  }
}

function plain() {
  const target: Any = {};
  const source: Any = { a: 1, b: "two", c: [3] };
  console.log(Object.assign(target, source) === target, target, target.c === source.c);
  source.a = 9;
  target.b = 8;
  console.log(source, target);
  console.log(Object.assign({}, source, { b: 0, z: 1 }, null, undefined, { a: 5 }));
  console.log(Object.assign({ z: 0, b: 1 }, source), Object.assign({}), Object.assign({}, "hi", 5));
  console.log(Object.assign(source, source));
  console.log(Object.assign(Object.create(null), source));
  console.log(Object.keys(Object.assign({}, { 2: "x", b: 1, 1: "y", a: 2 })));
  const symbol = Symbol("s");
  console.log(Object.assign({}, { [symbol]: 1, a: 2 }));
}

function attributes() {
  const source: Any = { a: 1 };
  Object.defineProperty(source, "hidden", { value: 2, enumerable: false });
  source.b = 3;
  console.log(Object.getOwnPropertyDescriptors(Object.assign({}, source)));
  const target: Any = {};
  Object.defineProperty(target, "a", { value: 0, writable: true, enumerable: false, configurable: false });
  console.log(Object.getOwnPropertyDescriptors(Object.assign(target, source)));
  Object.defineProperty(target, "b", { writable: false });
  attempt("read-only", () => Object.assign(target, { a: 7, b: 8, c: 9 }));
  console.log(target.a, target.b, target.c);
  const frozenSource = Object.freeze({ a: 1, b: 2 });
  const copy: Any = Object.assign({}, frozenSource);
  copy.a = 5;
  console.log(copy, Object.isFrozen(copy));
  for (const close of [Object.preventExtensions, Object.seal, Object.freeze]) {
    const closed: Any = close({ a: 1 });
    attempt("closed", () => Object.assign(closed, { a: 2, b: 3 }));
    const empty: Any = close({});
    attempt("closed and empty", () => Object.assign(empty, { a: 2 }));
    console.log(closed, empty);
  }
}

function accessors() {
  const log: string[] = [];
  const source: Any = {
    first: 1,
    get second() {
      log.push("second");
      return this.first + 1;
    },
  };
  console.log(Object.assign({}, source), log);

  // A setter that changes the source: later properties are read when their turn comes.
  const from: Any = { a: 1, b: 2, c: 3 };
  const to: Any = {
    set a(value: number) {
      log.push(`a=${value}`);
      from.b = 20;
      delete from.c;
      from.d = 4;
    },
  };
  console.log(Object.assign(to, from).b, "c" in to, "d" in to, log);

  class Base {
    seen: unknown[] = [];
    set value(value: unknown) {
      this.seen.push(value);
    }
    get fixed() {
      return 1;
    }
  }
  class Derived extends Base {}
  console.log(Object.assign(new Derived() as Any, { value: 1, other: 2 }));
  attempt("getter only", () => Object.assign(new Derived() as Any, { fixed: 1 }));
  const heir: Any = Object.create({ set x(value: unknown) { log.push(`x=${value}`); } });
  console.log(Object.keys(Object.assign(heir, { x: 1, y: 2 })), log);
  const readOnly: Any = Object.create(Object.freeze({ x: 1 }));
  attempt("inherits read-only", () => Object.assign(readOnly, { x: 2 }));
}

function prototypes() {
  const parent = { greet: () => "hello" };
  const source = JSON.parse('{"a":1,"__proto__":{"b":2}}');
  const target: Any = Object.assign({}, source);
  console.log(target.b, Object.keys(target), Object.getPrototypeOf(target) === Object.prototype);

  // What an access found, or didn't, in a prototype that gets other properties.
  const base: Any = {};
  const heirs: Any[] = [Object.create(base), Object.create(base)];
  const read = () => heirs.map((heir) => heir.late);
  console.log(read(), read());
  Object.assign(base, { late: 1 });
  console.log(read());
  Object.assign(base, { late: 2, more: 3 }, parent);
  console.log(read(), heirs[0].greet());

  const proxy = new Proxy({} as Any, {
    set(target, key, value) {
      console.log("set", String(key));
      target[key] = value;
      return true;
    },
  });
  Object.assign(proxy, { a: 1, b: 2 });
  Object.assign(Object.create(proxy), { c: 1 });
  function callable() {}
  console.log(Object.assign(callable as Any, { name2: 1 }).name2, Object.assign([1, 2] as Any, { 1: 5, x: 1 }));
}

function characters(text: any, indexes: any[]) {
  return indexes.map((index) => text[index]);
}

export function main() {
  plain();
  attributes();
  accessors();
  prototypes();
  const indexes = [0, 1, 4, 5, 6, 7, -1, -0, 0.5, "0", "01", 2 ** 32, 2 ** 53, NaN, "length", null];
  console.log(characters("héllo😀", indexes));
  console.log(characters("😀", indexes), characters("", indexes), characters([1, 2], indexes));
  for (let i = -1; i < 4; i++) console.log("aż€"[i], ("abc" as any)[i], [i][0]);
}
