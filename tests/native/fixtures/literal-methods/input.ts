// Which methods of object literals do the same as arrow functions, and what tells the others apart.

function* numbers(): Generator<number> {
  yield* [1, 2];
}

function features(): unknown[] {
  const key = "computed";
  const it = {
    seen: 1,
    self() {
      return this.seen;
    },
    inner() {
      return [1].map(() => this.seen);
    },
    own() {
      return (function (this: unknown) {
        return this === undefined;
      })();
    },
    count(..._rest: unknown[]) {
      return arguments.length;
    },
    target() {
      return new.target === undefined;
    },
    inherited() {
      return super.toString === Object.prototype.toString;
    },
    *many() {
      yield* numbers();
    },
    async later(value = 2) {
      return (await value) + 1;
    },
    [key](a: number, b = a) {
      return a + b;
    },
    "quoted name"() {
      return "quoted";
    },
    1() {
      return "one";
    },
    get size() {
      return Object.keys(this).length;
    },
  };
  const results: unknown[] = [
    it.self(),
    it.inner(),
    it.own(),
    it.count(1, 2, 3),
    it.target(),
    it.inherited(),
    [...it.many()],
    it.computed(3),
    it["quoted name"](),
    it[1](),
    it.size,
  ];
  for (const [name, value] of Object.entries(it)) {
    if (typeof value !== "function") continue;
    const { length } = value;
    results.push([name, value.name, length, "prototype" in value]);
  }
  return results;
}

function proto(): unknown[] {
  const it: object = {
    __proto__() {
      return 1;
    },
  };
  return [Object.keys(it), Object.getPrototypeOf(it) === Object.prototype];
}

function construct(): string {
  const it = { make() {} };
  try {
    return String(new (it.make as unknown as new () => object)());
  } catch (error) {
    return (error as Error).constructor.name;
  }
}

export async function main(): Promise<unknown> {
  const later = {
    async wait(value: number) {
      return value * 2;
    },
  };
  return JSON.stringify([features(), proto(), construct(), await later.wait(21)]);
}
