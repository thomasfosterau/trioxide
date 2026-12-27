// Lists of `Object.entries` for objects that only untyped code knows, and objects made from pairs.

function copied<T>(value: T): T {
  if (value === null || typeof value !== "object") return value;
  if (Array.isArray(value)) return value.map((item) => copied(item)) as unknown as T;
  return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, copied(item)])) as T;
}

function equal(left: unknown, right: unknown): boolean {
  if (Object.is(left, right)) return true;
  if (typeof left !== "object" || typeof right !== "object" || !left || !right) return false;
  const names = Object.keys(left);
  if (names.length !== Object.keys(right).length) return false;
  return names.every(
    (name) =>
      Object.hasOwn(right, name) &&
      equal((left as Record<string, unknown>)[name], (right as Record<string, unknown>)[name]),
  );
}

function flat(value: object, prefix = ""): Record<string, unknown> {
  const result: Record<string, unknown> = {};
  for (const [key, item] of Object.entries(value)) {
    if (item !== null && typeof item === "object") Object.assign(result, flat(item, `${prefix}${key}.`));
    else result[prefix + key] = item;
  }
  return result;
}

function sorted(value: any): any {
  const pairs = Object.entries(value).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
  return Object.fromEntries(pairs);
}

function without(value: any): any {
  return Object.fromEntries(Object.entries(value).filter(([, item]) => item !== undefined));
}

export function main(): void {
  const source = JSON.parse(
    '{"b":1,"a":{"list":[1,"two",null,{"deep":true}],"2":"x","1":"y"},"__proto__":{"own":1}}',
  );
  const copy = copied(source);
  console.log(JSON.stringify(copy), copy !== source, copy.a !== source.a, copy.a.list !== source.a.list);
  console.log(Object.hasOwn(copy, "__proto__"), Object.getPrototypeOf(copy) === Object.prototype);
  console.log(equal(source, copy), equal(source, { ...copy, b: 2 }), equal([1, [2]], [1, [2]]));
  console.log(equal(NaN, NaN), equal(0, -0), equal("a", "a"), equal({ a: undefined }, { b: undefined }));
  console.log(JSON.stringify(flat(source)));
  console.log(JSON.stringify(sorted(source)), JSON.stringify(sorted({ z: 1, y: [2], x: "3" })));
  console.log(JSON.stringify(Object.keys(without({ a: undefined, b: null, c: 0 }))));

  let reads = "";
  const watched = {
    get first() {
      reads += "first ";
      return 1;
    },
    get second() {
      reads += "second ";
      return { inner: 2 };
    },
  };
  console.log(JSON.stringify(copied<any>(watched)), reads);

  const kept = Object.entries(JSON.parse('{"q":1,"r":[2]}')) as [string, any][];
  kept.push(["s", kept.length]);
  kept[0][1] = "changed";
  console.log(kept, kept.length, kept[1], Object.fromEntries(kept));
  console.log(Object.entries("hi" as any), Object.entries(5 as any).length);
  try {
    Object.entries(JSON.parse("null"));
  } catch (error) {
    console.log((error as Error).name);
  }
  const proxy: any = new Proxy({ a: 1, b: 2 }, { ownKeys: () => ["b", "a"] });
  console.log(JSON.stringify(sorted(proxy)), JSON.stringify(copied(proxy)));
  console.log(Object.is(source, source), Object.is(source.b, 1), Object.is(-0, 0));
}
