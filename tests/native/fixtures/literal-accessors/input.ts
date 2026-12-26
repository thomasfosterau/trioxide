// Getters and setters of object literals: their order, names and attributes, and what replaces them.

function show(name: string, object: object): void {
  console.log(name, object, Object.keys(object));
  for (const key of Reflect.ownKeys(object)) {
    const { get, set, ...rest } = Object.getOwnPropertyDescriptor(object, key)!;
    console.log(key, get?.name, set?.name, get?.length, set?.length, get && "prototype" in get, rest);
  }
}

const symbol = Symbol("mark");
const described = Symbol();
let calls = 0;
const next = (): string => `key${++calls}`;

function box(start: number) {
  let value = start;
  return {
    before: 1,
    get value(): number {
      return value;
    },
    set value(it: number) {
      value = it;
    },
    after: 2,
  };
}

function replaced(): void {
  // What comes later replaces what was there, and keeps its place.
  show("getter over value", { a: 1, b: 2, get a() { return 3; } });
  show("value over getter", { get a() { return 3; }, b: 2, a: 1 });
  show("getter over getter", { get a() { return 1; }, set a(_) {}, get a() { return 2; } });
  show("setter alone", { set a(it: number) {}, b: 1 });
  show("spread over", { get a() { return 1; }, ...{ a: 5 } });
  show("spread before", { ...{ a: 5, c: 1 }, get a() { return 1; } });
}

function named(): void {
  show("keys", {
    get 1() { return "index"; },
    set 1(it) {},
    get 0() { return "first"; },
    get "with space"() { return 1; },
    get "quote\"d"() { return 1; },
    get [symbol]() { return "symbol"; },
    get [described]() { return "no description"; },
    get [next()]() { return "calculated"; },
    set [next()](it: unknown) {},
    get __proto__() { return "own"; },
  });
}

const base = {
  get word(): string {
    return "base";
  },
};
const derived = {
  __proto__: base,
  get word(): string {
    return `${super.word}, derived`;
  },
  get later(): () => string {
    return () => super.word;
  },
  set word(it: string) {
    console.log("set", it, super.word);
  },
};

export function main(): void {
  const one = box(1);
  const two = box(10);
  one.value += 5;
  two.value++;
  console.log(one.value, two.value, one, JSON.stringify(two));
  show("box", one);
  replaced();
  named();
  derived.word = "new";
  console.log(derived.word, derived.later());

  // The object can still be changed, and what its accessors see is the receiver.
  const counter = {
    count: 0,
    get double(): number {
      return this.count * 2;
    },
    set double(it: number) {
      this.count = it / 2;
    },
  };
  const child = Object.create(counter);
  child.double = 8;
  console.log(counter.count, child.count, child.double, counter.double);
  Object.defineProperty(counter, "double", { get: () => "redefined" });
  console.log(counter.double, Object.getOwnPropertyDescriptor(counter, "double")!.set?.name);
  delete (counter as { double?: number }).double;
  console.log(child.double, Object.keys(counter));

  const getter = Object.getOwnPropertyDescriptor(one, "value")!.get!;
  console.log(getter.call(undefined), String(getter).replace(/\s+/g, " "));
  try {
    new (getter as unknown as new () => object)();
  } catch (error) {
    console.log(String(error));
  }
  try {
    ({ get a() { return 1; } } as { a: number }).a = 2;
  } catch (error) {
    console.log(String(error));
  }
}
