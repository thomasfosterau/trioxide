import { hasOwn, isArray, keys, latest, replaceLatest } from "./held.js";
import * as held from "./held.js";
import { shadowed } from "./shadowed.js";

var own = {}.hasOwnProperty;
const isInteger = Number.isInteger;
const names = Object.getOwnPropertyNames;
const { hasOwnProperty } = Object.prototype;
const describe = Object.prototype.toString;

function attempt(run: () => unknown): unknown {
  try {
    return run();
  } catch (error) {
    return String(error);
  }
}

/** The same questions, asked through variables. */
function asked(value: any): void {
  console.log(isArray(value), describe.call(value), isInteger(value));
  console.log(attempt(() => hasOwn.call(value, "a")), attempt(() => own.call(value, "length")));
  console.log(attempt(() => hasOwnProperty.call(value, "a")), attempt(() => held.hasOwn.call(value, "a")));
  console.log(attempt(() => keys(value)), attempt(() => names(value)));
}

/** A `var` in a block, and one that is given another value, may hold something else. */
function changing(isSet: boolean, value: object): unknown[] {
  if (isSet) var keysOf = Object.keys;
  var valuesOf = Object.values;
  const before = valuesOf(value);
  valuesOf = () => ["changed"];
  return [attempt(() => keysOf(value)), before, valuesOf(value)];
}

/** The functions are still values. */
function passed(value: unknown[]): unknown[] {
  return [value.map(isArray), value.filter(isInteger), hasOwn === own, typeof keys, describe.name, hasOwn.length];
}

export function main(): void {
  for (const value of [undefined, null, 1, NaN, "text", [1, 2], { a: 1 }, new Map([["a", 1]]), Object.create({ a: 1 })]) {
    asked(value);
  }
  console.log(changing(true, { a: 1 }), changing(false, { a: 1 }));
  console.log(passed([[1], 2, "3"]));
  console.log(shadowed({ a: 1 }));
  console.log(latest({ a: 1 }));
  replaceLatest();
  console.log(latest({ a: 1 }));
  const seen: string[] = [];
  const proxy = new Proxy({ a: 1 }, {
    getOwnPropertyDescriptor: (target, name) => (seen.push(String(name)), Reflect.getOwnPropertyDescriptor(target, name)),
  });
  console.log(hasOwn.call(proxy, "a"), own.call(proxy, "b"), keys(proxy), seen);
  // Not as many arguments as they take.
  console.log((hasOwn as any).call({ undefined: 1 }), (isArray as any)(), (keys as any)({ b: 1 }, 2));
}
