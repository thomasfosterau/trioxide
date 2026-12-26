/** What kind of object a value is, as many libraries ask. */
function kind(value: unknown): string {
  return Object.prototype.toString.call(value).slice(8, -1);
}

const path: string[] = [];

/** Writes any value, key by key, as serialisers do. */
function written(value: any): string {
  if (value === null || typeof value !== "object") return JSON.stringify(value) ?? String(value);
  const type = kind(value);
  if (Object.getOwnPropertySymbols(value).length > 0) return `${type} with symbols`;
  const parts: string[] = [];
  for (const key of Object.keys(value)) {
    path.push(key);
    parts.push(`${path.join(".")}=${written(value[key])}`);
    path.pop();
  }
  return `${type}(${parts})`;
}

/** The elements that an array has, holes left out. */
function elements(list: unknown[]): string {
  let text = "";
  for (let index = -1; index <= list.length; index += 0.5) {
    if (Object.hasOwn(list, index)) text += `${index}:${kind(list[index])} `;
  }
  return text;
}

class Tagged {
  get [Symbol.toStringTag](): string {
    return "Tag";
  }
}

function attempt(run: () => unknown): unknown {
  try {
    return run();
  } catch (error) {
    return String(error);
  }
}

export function main(): void {
  const wide = Object.fromEntries(Array.from({ length: 40 }, (_, index) => [`key${index}`, index]));
  const own = Object.assign([1], { [Symbol.toStringTag]: "Mine" });
  const bare = Object.create(null);
  bare.a = 1;
  const values: any[] = [
    { a: 1, b: { c: [1, , "x"], d: null } }, [[], {}, [[1]]], wide, own, bare, new Tagged(),
    { [Symbol("hidden")]: 1 }, { [Symbol.toStringTag]: "Its" }, { ...wide, [Symbol.toStringTag]: "Wide" },
    Object.create({ [Symbol.toStringTag]: "Inherited" }), Object.create({ x: 1 }), Object.create([]),
    Array.from({ length: 12 }, (_, index) => index * index), new Date(0), /a/, () => 1, Math, JSON,
    new Map(), Promise.resolve(), new Error("e"), Object(1), new Proxy({}, {}), new Proxy([], {}), class {},
    Object.setPrototypeOf([1], Tagged.prototype), (function () { return arguments; })(), undefined, null, 1, "s",
  ];
  for (const value of values) console.log(kind(value), Object.prototype.toString.call(value));
  for (const value of values.slice(0, 13)) console.log(written(value));

  const list: any = [1, , "three", undefined, [4]];
  for (const key of ["0", "1", "2", "3", "4", "5", "00", "01", "1.0", "-1", "", "9", "4294967295", "length", "at"]) {
    console.log([key], typeof list[key], Object.hasOwn(list, key));
  }
  console.log(elements(list), elements([]));

  const popped: any = [1, , undefined, {}];
  while (popped.length > 0) console.log(kind(popped.pop()), popped.length);
  console.log(popped.pop(), popped.length);
  const others: any[] = [
    { length: 2, 1: "b", pop: Array.prototype.pop }, { pop: () => "own" }, Object.assign([1], { pop: () => "its" }),
    Object.freeze([1, 2]), {}, null,
  ];
  for (const it of others) console.log(attempt(() => it.pop()), it && it.length);
  class Stack extends Array<number> {
    override pop(): number | undefined {
      return (super.pop() ?? 0) * 2;
    }
  }
  const stack: any = Stack.of(1, 2);
  console.log(stack.pop(), stack.pop(), stack.pop(), kind(stack));

  for (const number of [0, 7, 9, 10, 99, 100, -1, 1.5]) console.log(String(number), `${number}`.length);
}
