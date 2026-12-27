// The same few places of the program see plain objects first and then objects that have the same own
// properties, or none, but keep some of what they have elsewhere.
const log = (...parts: unknown[]) => console.log(...parts);

const name = (of: any) => of.name;
const length = (of: any) => of.length;
const third = (of: any) => of["1.5"];
const at = (of: any) => of.at?.(0);
const assign = (of: any, value: unknown) => {
  of.added = value;
};
const attempt = (run: () => unknown) => {
  try {
    return run();
  } catch (error) {
    return (error as Error).name;
  }
};

class Point {
  name: string;
  length: number;
  constructor(name: string, length: number) {
    this.name = name;
    this.length = length;
  }
}

const learn = (object: () => object) => {
  for (let i = 0; i < 100; i++) {
    const made = object();
    name(made);
    length(made);
    third(made);
    attempt(() => at(made));
  }
};

function show(what: string, object: any) {
  const count = attempt(() => length(object));
  log(what, name(object), count, third(object), attempt(() => at(object)));
}

function kinds(): [string, unknown][] {
  const point: any = new Point("point", 2);
  function named(a: number, b: number) {
    return a + b;
  }
  class Shouting extends Function {}
  const typed = new Uint8Array([7, 8]);
  const withArguments = (function (..._: unknown[]) {
    return arguments;
  })(1, 2, 3);
  return [
    ["function", named],
    ["arrow", (a: number) => a],
    ["bound", named.bind(null, 1)],
    ["subclass", new Shouting("a", "return a")],
    ["array", [4, 5, 6]],
    ["typed", typed],
    ["string", Object("text")],
    ["arguments", withArguments],
    ["error", new RangeError("wrong")],
    ["proxy", new Proxy({}, { get: (_, key) => `got ${String(key)}` })],
    ["instance", point],
    ["inherits an array", Object.create([1, 2])],
    ["inherits Array.prototype", Object.create(Array.prototype)],
    ["inherits Function.prototype", Object.create(Function.prototype)],
    ["inherits a typed array", Object.create(typed)],
    ["plain", { name: "plain", length: 1 }],
    ["empty", {}],
    ["map", new Map([[1, 2]])],
  ];
}

function reads() {
  const learned: [string, () => object][] = [
    ["an own name", () => ({ name: "own", length: 9 })],
    ["nothing", () => ({})],
    ["an array's prototype", () => Object.create(Array.prototype)],
    ["a function's prototype", () => Object.create(Function.prototype)],
    ["an array", () => []],
    ["a function", () => () => {}],
  ];
  for (const [what, object] of learned) {
    log("after", what);
    learn(object);
    for (const [kind, value] of kinds()) show(kind, value);
  }
}

function additions() {
  const base: any = {};
  const make = () => Object.create(base);
  const keep: any[] = [];
  for (let i = 0; i < 50; i++) {
    const made = make();
    assign(made, i);
    keep.push(made);
  }
  log(keep[49].added, Object.keys(keep[49]));

  const fixed = Object.preventExtensions(make());
  log(attempt(() => assign(fixed, 1)), fixed.added);

  const child = Object.create(keep[0]);
  log(child.added);
  assign(child, "child");
  log(child.added, keep[0].added);

  const parent = make();
  const inherits = Object.create(parent);
  for (let i = 0; i < 5; i++) name(inherits);
  assign(parent, "parent");
  log(inherits.added);

  let set = 0;
  Object.defineProperty(base, "added", {
    set() {
      set++;
    },
    configurable: true,
  });
  const other = make();
  assign(other, 1);
  log(set, Object.keys(other));
  Object.defineProperty(base, "added", { value: "fixed", writable: false, configurable: true });
  log(attempt(() => assign(make(), 1)));
  delete base.added;
  const last = make();
  assign(last, 2);
  log(last.added, set);

  for (const [kind, value] of kinds()) {
    log(kind, attempt(() => assign(value, kind)), (value as any).added, name(value));
  }
}

function manyLayouts() {
  let sum = 0;
  for (let round = 0; round < 30; round++) {
    for (let i = 0; i < 20; i++) {
      const object: any = { ["key" + i]: i };
      const before = object.added;
      assign(object, i);
      if (before !== undefined || object.added !== i) throw new Error("mixed up");
      assign(object, i + 1);
      sum += object.added + Object.keys(object).length;
    }
  }
  log(sum);
}

export function main() {
  reads();
  additions();
  manyLayouts();
}
